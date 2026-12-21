import {
    ComputeBudgetInstruction,
    ComputeBudgetProgram,
    VersionedTransaction,
    SignatureResult,
    RpcResponseAndContext,
    Signer,
    TransactionInstruction,
    TransactionMessage,
    ConfirmOptions,
    TransactionSignature,
    PublicKey,
    AddressLookupTableAccount,
} from '@solana/web3.js';
import { Rpc } from '../rpc';
import { isLocalTest } from '../constants';

/**
 * Builds a versioned Transaction from instructions.
 *
 * @param instructions          instructions to include
 * @param payerPublicKey        fee payer public key
 * @param blockhash             blockhash to use
 * @param lookupTableAccounts   lookup table accounts to include
 *
 * @return VersionedTransaction
 */
export function buildTx(
    instructions: TransactionInstruction[],
    payerPublicKey: PublicKey,
    blockhash: string,
    lookupTableAccounts?: AddressLookupTableAccount[],
): VersionedTransaction {
    const messageV0 = new TransactionMessage({
        payerKey: payerPublicKey,
        recentBlockhash: blockhash,
        instructions,
    }).compileToV0Message(lookupTableAccounts);

    return new VersionedTransaction(messageV0);
}

/**
 * Build an unsigned v0 transaction with up to 10% headroom over simulated usage.
 * An existing limit is a ceiling. Preserve its position and all other instructions.
 * Call this before signing, with the complete instruction list and lookup tables.
 */
export async function buildTxWithComputeEstimate(
    rpc: Pick<Rpc, 'simulateTransaction'>,
    instructions: TransactionInstruction[],
    payerPublicKey: PublicKey,
    blockhash: string,
    lookupTableAccounts?: AddressLookupTableAccount[],
): Promise<VersionedTransaction> {
    const maxUnits = 1_400_000;
    const ixs = [...instructions];
    // Match only SetComputeUnitLimit (2), leaving other budget variants intact.
    let index = -1;
    for (const [i, ix] of ixs.entries()) {
        if (
            ix.programId.equals(ComputeBudgetProgram.programId) &&
            ix.data[0] === 2
        ) {
            if (index !== -1) {
                throw new Error('Duplicate compute unit limit');
            }
            index = i;
        }
    }
    let ceiling = maxUnits;
    if (index < 0) {
        ixs.unshift(
            ComputeBudgetProgram.setComputeUnitLimit({ units: maxUnits }),
        );
        index = 0;
    } else {
        const { units } = ComputeBudgetInstruction.decodeSetComputeUnitLimit(
            ixs[index],
        );
        ceiling = Math.min(units, maxUnits);
    }

    const build = () =>
        buildTx(ixs, payerPublicKey, blockhash, lookupTableAccounts);
    const { value } = await rpc.simulateTransaction(build(), {
        sigVerify: false,
    });
    if (value.err !== null) {
        throw new Error(
            `Transaction simulation failed: ${JSON.stringify(value.err)}`,
        );
    }
    const consumed = value.unitsConsumed;
    if (
        !consumed ||
        !Number.isSafeInteger(consumed) ||
        consumed < 0 ||
        consumed > ceiling
    ) {
        throw new Error('Invalid simulation unitsConsumed');
    }
    const units = Math.min(ceiling, Math.ceil((consumed * 11) / 10));
    ixs[index] = ComputeBudgetProgram.setComputeUnitLimit({ units });
    return build();
}

/**
 * Sends a versioned transaction and confirms it.
 *
 * @param rpc               connection to use
 * @param tx                versioned transaction to send
 * @param confirmOptions    confirmation options
 * @param blockHashCtx      blockhash context for confirmation
 *
 * @return TransactionSignature
 */
export async function sendAndConfirmTx(
    rpc: Rpc,
    tx: VersionedTransaction,
    confirmOptions?: ConfirmOptions,
    blockHashCtx?: { blockhash: string; lastValidBlockHeight: number },
): Promise<TransactionSignature> {
    const txId = await rpc.sendTransaction(tx, confirmOptions);

    await confirmTx(rpc, txId, confirmOptions, blockHashCtx);

    return txId;
}

/**
 * Confirms a transaction with a given txId.
 *
 * @param rpc               connection to use
 * @param txId              transaction signature to confirm
 * @param confirmOptions    confirmation options
 * @param blockHashCtx      blockhash context for confirmation
 * @return SignatureResult
 */
export async function confirmTx(
    rpc: Rpc,
    txId: string,
    confirmOptions?: ConfirmOptions,
    _blockHashCtx?: { blockhash: string; lastValidBlockHeight: number }, // TODO: add this back in.
): Promise<RpcResponseAndContext<SignatureResult>> {
    const commitment =
        confirmOptions?.commitment || rpc.commitment || 'confirmed';
    const timeout = 80_000;
    const interval = isLocalTest(rpc.rpcEndpoint) ? 200 : 1000;

    let elapsed = 0;

    const res = await new Promise<TransactionSignature>((resolve, reject) => {
        const intervalId = setInterval(async () => {
            elapsed += interval;

            if (elapsed >= timeout) {
                clearInterval(intervalId);
                reject(
                    new Error(`Transaction ${txId}'s confirmation timed out`),
                );
            }

            const status = await rpc.getSignatureStatuses([txId]);

            if (status?.value[0]?.confirmationStatus === commitment) {
                clearInterval(intervalId);
                resolve(txId);
            }
        }, interval);
    });

    const slot = await rpc.getSlot();
    await rpc.confirmTransactionIndexed(slot);

    return { context: { slot }, value: { err: null } };
}

/**
 * Builds a versioned Transaction from instructions and signs it.
 *
 * @param instructions          instructions to include in the transaction
 * @param payer                 payer of the transaction
 * @param blockhash             recent blockhash to use in the transaction
 * @param additionalSigners     non-feepayer signers to include in the
 *                              transaction
 * @param lookupTableAccounts   lookup table accounts to include in the
 *                              transaction
 */
export function buildAndSignTx(
    instructions: TransactionInstruction[],
    payer: Signer,
    blockhash: string,
    additionalSigners: Signer[] = [],
    lookupTableAccounts?: AddressLookupTableAccount[],
): VersionedTransaction {
    if (additionalSigners.includes(payer))
        throw new Error('payer must not be in additionalSigners');
    const allSigners = [payer, ...additionalSigners];

    const tx = buildTx(
        instructions,
        payer.publicKey,
        blockhash,
        lookupTableAccounts,
    );

    tx.sign(allSigners);

    return tx;
}
