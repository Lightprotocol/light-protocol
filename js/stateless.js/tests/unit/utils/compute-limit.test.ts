import { describe, expect, it, vi } from 'vitest';
import {
    AddressLookupTableAccount,
    ComputeBudgetInstruction,
    ComputeBudgetProgram,
    PublicKey,
    SystemProgram,
    TransactionMessage,
    VersionedTransaction,
} from '@solana/web3.js';
import type { Rpc } from '../../../src/rpc';
import { buildTxWithComputeEstimate } from '../../../src/utils/send-and-confirm';

const payer = new PublicKey(new Uint8Array(32).fill(1));
const blockhash = PublicKey.default.toBase58();
const transfer = SystemProgram.transfer({
    fromPubkey: payer,
    toPubkey: new PublicKey(new Uint8Array(32).fill(2)),
    lamports: 1,
});

const instructions = (tx: VersionedTransaction) =>
    TransactionMessage.decompile(tx.message).instructions;

function probe(unitsConsumed?: number, err: string | null = null) {
    const simulateTransaction = vi.fn(async (_tx: VersionedTransaction) => ({
        context: { slot: 1 },
        value: { unitsConsumed, err, logs: null },
    }));
    return {
        simulateTransaction: simulateTransaction as typeof simulateTransaction &
            Rpc['simulateTransaction'],
    };
}

describe('buildTxWithComputeEstimate', () => {
    it('simulates one unsigned transaction and rounds the margin up', async () => {
        const rpc = probe(100_001);
        const input = [transfer];
        const tx = await buildTxWithComputeEstimate(
            rpc,
            input,
            payer,
            blockhash,
        );
        expect(rpc.simulateTransaction).toHaveBeenCalledTimes(1);
        const [unsigned] = rpc.simulateTransaction.mock.calls[0];
        expect(unsigned.signatures[0]).toEqual(new Uint8Array(64));
        expect(
            ComputeBudgetInstruction.decodeSetComputeUnitLimit(
                instructions(unsigned)[0],
            ).units,
        ).toBe(1_400_000);
        expect(
            ComputeBudgetInstruction.decodeSetComputeUnitLimit(
                instructions(tx)[0],
            ).units,
        ).toBe(110_002);
        expect(tx.message.recentBlockhash).toBe(blockhash);
        expect(input).toEqual([transfer]);
    });

    it('respects the existing ceiling and preserves price and ordering', async () => {
        const price = ComputeBudgetProgram.setComputeUnitPrice({
            microLamports: 321,
        });
        const limit = ComputeBudgetProgram.setComputeUnitLimit({
            units: 350_000,
        });
        const input = [price, limit, transfer];
        const tx = await buildTxWithComputeEstimate(
            probe(340_000),
            input,
            payer,
            blockhash,
        );
        expect(instructions(tx).map(ix => ix.data)).toEqual(
            input.map(ix => ix.data),
        );
        expect(input[1]).toBe(limit);
    });

    it('lowers a limit in place and retains the lookup table', async () => {
        const table = new AddressLookupTableAccount({
            key: new PublicKey(new Uint8Array(32).fill(3)),
            state: {
                addresses: [transfer.keys[1].pubkey],
                deactivationSlot: BigInt('18446744073709551615'),
                lastExtendedSlot: 0,
                lastExtendedSlotStartIndex: 0,
            },
        });
        const limit = ComputeBudgetProgram.setComputeUnitLimit({
            units: 350_000,
        });
        const rpc = probe(100_000);
        const tx = await buildTxWithComputeEstimate(
            rpc,
            [transfer, limit],
            payer,
            blockhash,
            [table],
        );
        const [unsigned] = rpc.simulateTransaction.mock.calls[0];
        for (const message of [unsigned.message, tx.message]) {
            expect(message.addressTableLookups).toHaveLength(1);
            expect(message.addressTableLookups[0].accountKey).toEqual(
                table.key,
            );
        }
        const decoded = TransactionMessage.decompile(tx.message, {
            addressLookupTableAccounts: [table],
        });
        expect(decoded.instructions).toHaveLength(2);
        expect(decoded.instructions[1].data).toEqual(
            ComputeBudgetProgram.setComputeUnitLimit({ units: 110_000 }).data,
        );
        expect(
            ComputeBudgetInstruction.decodeSetComputeUnitLimit(limit).units,
        ).toBe(350_000);
    });

    it('rejects duplicate limits before simulation', async () => {
        const rpc = probe(100);
        const limit = ComputeBudgetProgram.setComputeUnitLimit({ units: 200 });
        await expect(
            buildTxWithComputeEstimate(
                rpc,
                [limit, transfer, limit],
                payer,
                blockhash,
            ),
        ).rejects.toThrow('Duplicate compute unit limit');
        expect(rpc.simulateTransaction).not.toHaveBeenCalled();
    });

    it('rejects failures and invalid usage', async () => {
        for (const rpc of [
            probe(1, 'BlockhashNotFound'),
            probe(),
            probe(0),
            probe(1_400_001),
        ]) {
            await expect(
                buildTxWithComputeEstimate(rpc, [transfer], payer, blockhash),
            ).rejects.toThrow();
        }
    });
});
