use anchor_compressed_token::ErrorCode;
use anchor_lang::prelude::ProgramError;
use arrayvec::ArrayVec;
use light_account_checks::packed_accounts::ProgramPackedAccounts;
use light_compressed_account::pubkey::AsPubkey;
use light_program_profiler::profile;
use light_token_interface::{
    instructions::transfer2::{
        ZCompressedTokenInstructionDataTransfer2, ZCompression, ZCompressionMode,
    },
    TokenError,
};
use pinocchio::account_info::AccountInfo;
use spl_pod::solana_msg::msg;

use super::check_extensions::MintExtensionCache;
use crate::{
    shared::{
        convert_program_error,
        transfer_lamports::{multi_transfer_lamports, Transfer},
    },
    LIGHT_CPI_SIGNER, MAX_COMPRESSIONS, MAX_PACKED_ACCOUNTS,
};

pub mod ctoken;
pub mod spl;

pub use ctoken::{
    close_for_compress_and_close, compress_or_decompress_ctokens, CTokenCompressionInputs,
    DecompressCompressOnlyInputs,
};

const SPL_TOKEN_ID: &[u8; 32] = &spl_token::ID.to_bytes();
const SPL_TOKEN_2022_ID: &[u8; 32] = &spl_token_2022::ID.to_bytes();
const ID: &[u8; 32] = &LIGHT_CPI_SIGNER.program_id;

/// Process native compressions/decompressions with token accounts
///
/// # Arguments
/// * `max_top_up` - Maximum lamports for rent and top-up combined. Transaction fails if exceeded. (u16::MAX = no limit, 0 = no top-ups allowed)
/// * `compression_to_input` - Lookup array mapping compression index to input index for decompress operations
#[profile]
pub fn process_token_compression<'a>(
    fee_payer: &AccountInfo,
    inputs: &'a ZCompressedTokenInstructionDataTransfer2<'a>,
    packed_accounts: &'a ProgramPackedAccounts<'a, AccountInfo>,
    cpi_authority: &AccountInfo,
    max_top_up: u16,
    mint_cache: &'a MintExtensionCache,
    compression_to_input: &[Option<u8>; MAX_COMPRESSIONS],
) -> Result<(), ProgramError> {
    if let Some(compressions) = inputs.compressions.as_ref() {
        if compressions.len() > MAX_COMPRESSIONS {
            msg!(
                "Too many compressions: {} provided, maximum {} allowed",
                compressions.len(),
                MAX_COMPRESSIONS
            );
            return Err(ErrorCode::TooManyCompressionTransfers.into());
        }
        let mut transfer_map = [0u64; MAX_PACKED_ACCOUNTS];
        // Initialize budget: max_top_up is in units of 1,000 lamports (max ~65.5M lamports).
        // +1 allows exact match (total == max_top_up * 1000).
        let mut lamports_budget = (max_top_up as u64).saturating_mul(1000).saturating_add(1);

        for (compression_index, compression) in compressions.iter().enumerate() {
            let account_index = compression.source_or_recipient as usize;
            if account_index >= MAX_PACKED_ACCOUNTS {
                msg!(
                    "Account index {} out of bounds, max {} allowed",
                    account_index,
                    MAX_PACKED_ACCOUNTS
                );
                return Err(ErrorCode::TooManyCompressionTransfers.into());
            }

            let source_or_recipient = packed_accounts.get_u8(
                compression.source_or_recipient,
                "compression source or recipient",
            )?;

            // Lookup cached mint extension checks (cache was built with skip logic already applied)
            // This should never fail since build_mint_extension_cache adds all compression mints.
            let mint_checks = mint_cache
                .get_by_key(&compression.mint)
                .cloned()
                .ok_or(ErrorCode::MintNotInCache)?;

            // Withdrawal only: compress from ctoken accounts, decompress to spl accounts.
            if !matches!(
                (&compression.mode, source_or_recipient.owner() == ID),
                (ZCompressionMode::Compress, true) | (ZCompressionMode::Decompress, false)
            ) {
                msg!("Transfer2 is withdrawal only");
                return Err(ErrorCode::WithdrawalOnly.into());
            }

            match source_or_recipient.owner() {
                ID => {
                    let decompress_with_compress_only_inputs =
                        DecompressCompressOnlyInputs::try_extract(
                            compression,
                            compression_index,
                            compression_to_input,
                            inputs,
                        )?;

                    ctoken::process_ctoken_compressions(
                        inputs,
                        compression,
                        source_or_recipient,
                        packed_accounts,
                        Some(mint_checks),
                        &mut transfer_map[account_index],
                        &mut lamports_budget,
                        decompress_with_compress_only_inputs,
                    )?;
                }
                SPL_TOKEN_ID => {
                    // CompressedOnly inputs must decompress to CToken accounts to preserve
                    // extension state (frozen, delegated, withheld fees).
                    if compression_to_input[compression_index].is_some() {
                        msg!("CompressedOnly inputs must decompress to CToken account");
                        return Err(ErrorCode::CompressedOnlyRequiresCTokenDecompress.into());
                    }

                    spl::process_spl_compressions(
                        compression,
                        &SPL_TOKEN_ID.to_pubkey_bytes(),
                        source_or_recipient,
                        packed_accounts,
                        cpi_authority,
                        false, // SPL Token has no extensions
                    )?;
                }
                SPL_TOKEN_2022_ID => {
                    // CompressedOnly inputs must decompress to CToken accounts to preserve
                    // extension state (frozen, delegated, withheld fees).
                    if compression_to_input[compression_index].is_some() {
                        msg!("CompressedOnly inputs must decompress to CToken account");
                        return Err(ErrorCode::CompressedOnlyRequiresCTokenDecompress.into());
                    }

                    // Enforce extension state for SPL compress (paused, non-zero fees, non-nil hook).
                    // Decompress bypasses because it's exiting compressed state.
                    if compression.mode.is_compress() {
                        mint_checks.enforce_extension_state()?;
                    }

                    // Propagate whether mint is restricted to enable correct derivation of the spl interface pda.
                    let is_restricted = mint_checks.has_restricted_extensions;
                    spl::process_spl_compressions(
                        compression,
                        &SPL_TOKEN_2022_ID.to_pubkey_bytes(),
                        source_or_recipient,
                        packed_accounts,
                        cpi_authority,
                        is_restricted,
                    )?;
                }
                _ => {
                    msg!(
                        "source_or_recipient {:?}",
                        solana_pubkey::Pubkey::new_from_array(*source_or_recipient.key())
                    );
                    msg!(
                        "Invalid token program ID {:?}",
                        solana_pubkey::Pubkey::from(*source_or_recipient.owner())
                    );
                    return Err(ProgramError::InvalidInstructionData);
                }
            };
        }

        let transfers: ArrayVec<Transfer, MAX_PACKED_ACCOUNTS> = transfer_map
            .iter()
            .enumerate()
            .filter_map(|(index, &amount)| {
                if amount != 0 {
                    Some((index as u8, amount))
                } else {
                    None
                }
            })
            .map(|(index, amount)| {
                Ok(Transfer {
                    account: packed_accounts.get_u8(index, "transfer account")?,
                    amount,
                })
            })
            .collect::<Result<ArrayVec<Transfer, MAX_PACKED_ACCOUNTS>, ProgramError>>()?;

        if !transfers.is_empty() {
            // Check budget wasn't exhausted (0 means exceeded max_top_up)
            // u16::MAX means no limit, 0 means no top-ups allowed
            if max_top_up != u16::MAX && lamports_budget == 0 {
                return Err(TokenError::MaxTopUpExceeded.into());
            }
            multi_transfer_lamports(fee_payer, &transfers).map_err(convert_program_error)?
        }
    }
    Ok(())
}

/// Validate compression fields based on compression mode
#[profile]
#[inline(always)]
pub(crate) fn validate_compression_mode_fields(
    compression: &ZCompression,
) -> Result<(), ProgramError> {
    match compression.mode {
        ZCompressionMode::Decompress => {
            // the authority field is not used.
            if compression.authority != 0 {
                msg!("authority must be 0 for Decompress mode");
                return Err(ProgramError::InvalidInstructionData);
            }
        }
        ZCompressionMode::Compress | ZCompressionMode::CompressAndClose => {
            // No additional validation needed for regular compress
        }
    }

    Ok(())
}
