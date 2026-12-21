import {
    AccountRole,
    address,
    compileTransaction,
    decompileTransactionMessage,
    getCompiledTransactionMessageDecoder,
} from '@solana/kit';
import {
    ComputeBudgetProgram,
    Keypair,
    SystemProgram,
    TransactionInstruction,
} from '@solana/web3.js';
import { describe, expect, it } from 'vitest';

import { LightSystemProgram } from '../../../src/programs';
import {
    localTestActiveStateTreeInfos,
    defaultStaticAccountsStruct,
    invokeAccountsLayout,
} from '../../../src';
import { buildV1Message } from '../../../src/kit';

const lifetime = {
    blockhash: 'GqdFtdM7zzWw33YyHtBNwPhyBsdYKcfm9gT47bWnbHvs',
    lastValidBlockHeight: 100,
};

const config = {
    loadedAccountsDataSizeLimit: 64 * 1024 * 1024,
    computeUnitLimit: 350_000,
    priorityFeeLamports: 15_000n,
};

describe('buildV1Message', () => {
    it('converts a real Light compress instruction and preserves account roles and data', async () => {
        const payer = Keypair.generate().publicKey;
        const recipient = Keypair.generate().publicKey;
        const instruction = await LightSystemProgram.compress({
            payer,
            toAddress: recipient,
            lamports: 1_000,
            outputStateTreeInfo: localTestActiveStateTreeInfos()[0]!,
        });

        const message = buildV1Message([instruction], payer, lifetime, config);
        const decoded = decompileTransactionMessage(
            getCompiledTransactionMessageDecoder().decode(
                compileTransaction(message).messageBytes,
            ),
        );

        expect(message.version).toBe(1);
        expect(message.instructions).toHaveLength(1);
        expect(decoded.version).toBe(1);
        if (decoded.version !== 1) throw new Error('Expected V1');
        expect(decoded.config).toEqual(config);
        expect(message.instructions[0]?.programAddress).toBe(
            address(instruction.programId.toBase58()),
        );
        expect(decoded.instructions[0]?.data).toEqual(
            new Uint8Array(instruction.data),
        );

        expect(
            decoded.instructions[0]?.accounts?.map(meta => meta.address),
        ).toEqual(instruction.keys.map(meta => meta.pubkey.toBase58()));
        expect(message.instructions[0]?.accounts?.[0].role).toBe(
            AccountRole.WRITABLE_SIGNER,
        );
        expect(message.instructions[0]?.accounts?.[7]).toEqual({
            address: address(instruction.programId.toBase58()),
            role: AccountRole.READONLY,
        });
    });

    it('keeps the decompression recipient writable when present', () => {
        const payer = Keypair.generate().publicKey;
        const recipient = Keypair.generate().publicKey;
        const accounts = invokeAccountsLayout({
            ...defaultStaticAccountsStruct(),
            feePayer: payer,
            authority: payer,
            solPoolPda: LightSystemProgram.deriveCompressedSolPda(),
            decompressionRecipient: recipient,
            systemProgram: SystemProgram.programId,
        });
        expect(accounts[7]).toEqual({
            pubkey: recipient,
            isSigner: false,
            isWritable: true,
        });
    });

    it('moves compute budget instructions into the V1 header', () => {
        const payer = Keypair.generate().publicKey;
        const userInstruction = new TransactionInstruction({
            keys: [],
            programId: SystemProgram.programId,
            data: Buffer.from([1, 2, 3]),
        });
        const message = buildV1Message(
            [
                ComputeBudgetProgram.setComputeUnitLimit({ units: 200_000 }),
                ComputeBudgetProgram.setComputeUnitPrice({
                    microLamports: 75_001,
                }),
                userInstruction,
            ],
            payer,
            lifetime,
            { loadedAccountsDataSizeLimit: 32_768 },
        );

        expect(message.instructions).toHaveLength(1);
        expect(message.config).toEqual({
            computeUnitLimit: 200_000,
            loadedAccountsDataSizeLimit: 32_768,
            priorityFeeLamports: 15_001n,
        });
    });

    const payer = Keypair.generate().publicKey;
    const action = SystemProgram.transfer({
        fromPubkey: payer,
        toPubkey: Keypair.generate().publicKey,
        lamports: 1,
    });

    it('rejects duplicate and malformed budget instructions', () => {
        const limit = ComputeBudgetProgram.setComputeUnitLimit({
            units: 200_000,
        });
        const price = ComputeBudgetProgram.setComputeUnitPrice({
            microLamports: 1,
        });
        const malformed = new TransactionInstruction({
            programId: limit.programId,
            keys: [],
            data: Buffer.from([2, 1]),
        });
        expect(() =>
            buildV1Message([limit, limit, action], payer, lifetime, {
                loadedAccountsDataSizeLimit: 32768,
            }),
        ).toThrow(/Duplicate compute/);
        expect(() =>
            buildV1Message([price, action], payer, lifetime, config),
        ).toThrow(/Duplicate priority/);
        expect(() =>
            buildV1Message([malformed, action], payer, lifetime, config),
        ).toThrow(/malformed/);
        expect(() =>
            buildV1Message(
                [
                    ComputeBudgetProgram.requestHeapFrame({ bytes: 32768 }),
                    action,
                ],
                payer,
                lifetime,
                config,
            ),
        ).toThrow(/Unsupported/);
    });

    it('rejects absent or out-of-range resource requests', () => {
        for (const overrides of [
            { computeUnitLimit: undefined },
            { computeUnitLimit: 1_400_001 },
            { loadedAccountsDataSizeLimit: 0 },
            { loadedAccountsDataSizeLimit: 64 * 1024 * 1024 + 1 },
            { priorityFeeLamports: -1n },
            { priorityFeeLamports: 1n << 64n },
        ]) {
            expect(() =>
                buildV1Message([action], payer, lifetime, {
                    ...config,
                    ...overrides,
                }),
            ).toThrow(RangeError);
        }
    });

    it('rejects a message exceeding the V1 wire limit', () => {
        const instruction = new TransactionInstruction({
            keys: [],
            programId: SystemProgram.programId,
            data: Buffer.alloc(4096),
        });
        expect(() =>
            buildV1Message([instruction], payer, lifetime, config),
        ).toThrow(/size|bytes/i);
    });
});
