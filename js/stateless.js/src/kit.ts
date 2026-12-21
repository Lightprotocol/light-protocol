import {
    fromLegacyPublicKey,
    fromLegacyTransactionInstruction,
} from '@solana/compat';
import {
    appendTransactionMessageInstructions,
    assertIsTransactionMessageWithinSizeLimit,
    blockhash,
    createTransactionMessage,
    pipe,
    setTransactionMessageConfig,
    setTransactionMessageFeePayer,
    setTransactionMessageLifetimeUsingBlockhash,
    type TransactionMessage,
    type TransactionMessageWithBlockhashLifetime,
    type TransactionMessageWithFeePayer,
    type TransactionMessageWithinSizeLimit,
    type V1TransactionConfig,
} from '@solana/kit';
import {
    ComputeBudgetInstruction,
    ComputeBudgetProgram,
    type BlockhashWithExpiryBlockHeight,
    type PublicKey,
    type TransactionInstruction,
} from '@solana/web3.js';

type V1Message = Extract<TransactionMessage, { version: 1 }> &
    TransactionMessageWithBlockhashLifetime &
    TransactionMessageWithFeePayer &
    TransactionMessageWithinSizeLimit;

type TransactionConfig = Required<
    Pick<
        V1TransactionConfig,
        | 'computeUnitLimit'
        | 'loadedAccountsDataSizeLimit'
        | 'priorityFeeLamports'
    >
>;

/** Resource requests for a Solana V1 message. The priority fee is a total in lamports. */
export type V1MessageOptions = Pick<
    TransactionConfig,
    'loadedAccountsDataSizeLimit'
> &
    Partial<
        Pick<TransactionConfig, 'computeUnitLimit' | 'priorityFeeLamports'>
    >;

/**
 * Build an unsigned Solana V1 message from Light instructions. Each budget
 * setting must come from either the instructions or the options, never both.
 * Unlike buildTx, V1 stores all account addresses inline.
 */
export function buildV1Message(
    instructions: readonly TransactionInstruction[],
    payer: PublicKey,
    lifetime: BlockhashWithExpiryBlockHeight,
    options: V1MessageOptions,
): V1Message {
    const { loadedAccountsDataSizeLimit } = options;
    let { computeUnitLimit, priorityFeeLamports } = options;
    let microLamports: bigint | undefined;
    const actions: V1Message['instructions'][number][] = [];
    for (const ix of instructions) {
        if (!ix.programId.equals(ComputeBudgetProgram.programId)) {
            actions.push(fromLegacyTransactionInstruction(ix));
            continue;
        }
        // Solana V1 ignores Compute Budget instructions. Only translate
        // the two canonical layouts emitted by the SDK.
        if (ix.keys.length !== 0) {
            throw new Error(
                'Unexpected accounts on compute budget instruction',
            );
        }
        const kind = ComputeBudgetInstruction.decodeInstructionType(ix);
        if (kind === 'SetComputeUnitLimit' && ix.data.length === 5) {
            if (computeUnitLimit !== undefined) {
                throw new Error('Duplicate compute unit limit');
            }
            computeUnitLimit =
                ComputeBudgetInstruction.decodeSetComputeUnitLimit(ix).units;
        } else if (kind === 'SetComputeUnitPrice' && ix.data.length === 9) {
            if (
                microLamports !== undefined ||
                priorityFeeLamports !== undefined
            ) {
                throw new Error('Duplicate priority fee');
            }
            microLamports = BigInt(
                ComputeBudgetInstruction.decodeSetComputeUnitPrice(ix)
                    .microLamports,
            );
        } else {
            throw new Error(
                'Unsupported or malformed compute budget instruction',
            );
        }
    }

    if (!actions.length) throw new Error('Expected at least one action');
    if (
        computeUnitLimit === undefined ||
        !Number.isInteger(computeUnitLimit) ||
        computeUnitLimit < 1 ||
        computeUnitLimit > 1_400_000
    ) {
        throw new RangeError('Expected a compute unit limit from 1 to 1400000');
    }
    if (
        !Number.isInteger(loadedAccountsDataSizeLimit) ||
        loadedAccountsDataSizeLimit < 1 ||
        loadedAccountsDataSizeLimit > 64 * 1024 * 1024
    ) {
        throw new RangeError(
            'Expected a loaded accounts data size limit from 1 byte to 64 MiB',
        );
    }
    if (
        !Number.isSafeInteger(lifetime.lastValidBlockHeight) ||
        lifetime.lastValidBlockHeight < 0
    ) {
        throw new RangeError('Invalid last valid block height');
    }
    // A legacy price bids per requested CU. V1 charges a whole-lamport total.
    if (priorityFeeLamports === undefined)
        priorityFeeLamports =
            ((microLamports ?? BigInt(0)) * BigInt(computeUnitLimit) +
                BigInt(999_999)) /
            BigInt(1_000_000);
    if (
        typeof priorityFeeLamports !== 'bigint' ||
        BigInt.asUintN(64, priorityFeeLamports) !== priorityFeeLamports
    ) {
        throw new RangeError(
            'Priority fee must fit in an unsigned 64-bit integer',
        );
    }

    const config: TransactionConfig = {
        computeUnitLimit,
        loadedAccountsDataSizeLimit,
        priorityFeeLamports,
    };
    const message = pipe(
        createTransactionMessage({ version: 1 }),
        tx => setTransactionMessageFeePayer(fromLegacyPublicKey(payer), tx),
        tx =>
            setTransactionMessageLifetimeUsingBlockhash(
                {
                    blockhash: blockhash(lifetime.blockhash),
                    lastValidBlockHeight: BigInt(lifetime.lastValidBlockHeight),
                },
                tx,
            ),
        tx => appendTransactionMessageInstructions(actions, tx),
        tx => setTransactionMessageConfig(config, tx),
    );
    assertIsTransactionMessageWithinSizeLimit(message);
    return message;
}
