use core::mem::offset_of;

use borsh::BorshSerialize;
use light_account_checks::{
    account_info::test_account_info::pinocchio::{get_account_info, pubkey_unique},
    discriminator::Discriminator,
};
use light_batched_merkle_tree::{
    merkle_tree::BatchedMerkleTreeAccount,
    merkle_tree_metadata::BatchedMerkleTreeMetadata,
    queue::{BatchedQueueAccount, BatchedQueueMetadata},
};
use light_compressed_account::{
    constants::{
        ACCOUNT_COMPRESSION_AUTHORITY_PDA, ACCOUNT_COMPRESSION_PROGRAM_ID,
        ADDRESS_MERKLE_TREE_ACCOUNT_DISCRIMINATOR, QUEUE_ACCOUNT_DISCRIMINATOR,
        REGISTERED_PROGRAM_PDA, STATE_MERKLE_TREE_ACCOUNT_DISCRIMINATOR,
    },
    instruction_data::{
        cpi_context::CompressedCpiContext,
        data::{
            InstructionDataInvoke, NewAddressParamsPacked, OutputCompressedAccountWithPackedContext,
        },
        invoke_cpi::InstructionDataInvokeCpi,
        with_account_info::{
            CompressedAccountInfo, InstructionDataInvokeCpiWithAccountInfo, OutAccountInfo,
        },
        with_readonly::InstructionDataInvokeCpiWithReadOnly,
        zero_copy::ZInstructionDataInvokeCpi,
    },
};
use light_merkle_tree_metadata::{
    access::AccessMetadata, merkle_tree::MerkleTreeMetadata, queue::QueueMetadata,
};
use light_system_program_pinocchio::{
    account_compression_state::{
        address::AddressMerkleTreeAccount, queue::QueueAccount, state::StateMerkleTreeAccount,
    },
    accounts::{
        account_traits::{CpiContextAccountTrait, InvokeAccounts, SignerAccounts},
        remaining_account_checks::check_group_owner,
    },
    constants::{
        ALLOWED_INVOKING_PROGRAMS, CPI_AUTHORITY_PDA_BUMP, CPI_AUTHORITY_PDA_SEED,
        GROUP_AUTHORITY_PDA, MAX_OUTPUT_ACCOUNTS,
    },
    errors::SystemProgramError,
    invoke_cpi::processor::process_invoke_cpi,
    processor::cpi::create_cpi_data_and_context,
    Result, ID,
};
use light_zero_copy::traits::ZeroCopyAt;
use pinocchio::{account_info::AccountInfo, program_error::ProgramError, pubkey::Pubkey};

struct TestAccounts<'info> {
    fee_payer: &'info AccountInfo,
    authority: &'info AccountInfo,
    account_compression_authority: &'info AccountInfo,
    registered_program_pda: &'info AccountInfo,
}

impl<'info> SignerAccounts<'info> for TestAccounts<'info> {
    fn get_fee_payer(&self) -> &'info AccountInfo {
        self.fee_payer
    }

    fn get_authority(&self) -> &'info AccountInfo {
        self.authority
    }
}

impl<'info> InvokeAccounts<'info> for TestAccounts<'info> {
    fn get_registered_program_pda(&self) -> Result<&'info AccountInfo> {
        Ok(self.registered_program_pda)
    }

    fn get_account_compression_authority(&self) -> Result<&'info AccountInfo> {
        Ok(self.account_compression_authority)
    }

    fn get_sol_pool_pda(&self) -> Result<Option<&'info AccountInfo>> {
        Ok(None)
    }

    fn get_decompression_recipient(&self) -> Result<Option<&'info AccountInfo>> {
        Ok(None)
    }
}

impl<'info> CpiContextAccountTrait<'info> for TestAccounts<'info> {
    fn get_cpi_context_account(&self) -> Option<&'info AccountInfo> {
        None
    }
}

#[test]
fn test_pinned_account_compression_accounts() {
    let program_id = solana_pubkey::Pubkey::new_from_array(ID);
    let (authority, bump) =
        solana_pubkey::Pubkey::find_program_address(&[CPI_AUTHORITY_PDA_SEED], &program_id);
    assert_eq!(authority.to_bytes(), ACCOUNT_COMPRESSION_AUTHORITY_PDA);
    assert_eq!(bump, CPI_AUTHORITY_PDA_BUMP);
    let (registered_program_pda, _) = solana_pubkey::Pubkey::find_program_address(
        &[program_id.as_ref()],
        &ACCOUNT_COMPRESSION_PROGRAM_ID.into(),
    );
    assert_eq!(registered_program_pda.to_bytes(), REGISTERED_PROGRAM_PDA);
}

#[test]
fn test_create_cpi_data_and_context_rejects_unpinned_accounts() {
    let fee_payer = get_account_info(pubkey_unique(), Pubkey::default(), true, true, false, vec![]);
    let authority = get_account_info(
        pubkey_unique(),
        Pubkey::default(),
        true,
        false,
        false,
        vec![],
    );
    let valid_acp_auth = get_account_info(
        ACCOUNT_COMPRESSION_AUTHORITY_PDA,
        Pubkey::default(),
        false,
        false,
        false,
        vec![],
    );
    let valid_reg_pda = get_account_info(
        REGISTERED_PROGRAM_PDA,
        ACCOUNT_COMPRESSION_PROGRAM_ID,
        false,
        false,
        false,
        vec![],
    );
    let fake_acp_auth = get_account_info(
        pubkey_unique(),
        Pubkey::default(),
        true,
        false,
        false,
        vec![],
    );
    let fake_reg_pda = get_account_info(
        pubkey_unique(),
        ACCOUNT_COMPRESSION_PROGRAM_ID,
        false,
        false,
        false,
        vec![],
    );

    let valid = TestAccounts {
        fee_payer: &fee_payer,
        authority: &authority,
        account_compression_authority: &valid_acp_auth,
        registered_program_pda: &valid_reg_pda,
    };
    assert!(create_cpi_data_and_context(&valid, 0, 0, 0, 1, 0, None, &[]).is_ok());

    let wrong_auth = TestAccounts {
        account_compression_authority: &fake_acp_auth,
        ..valid
    };
    assert_eq!(
        create_cpi_data_and_context(&wrong_auth, 0, 0, 0, 1, 0, None, &[]).err(),
        Some(ProgramError::from(
            SystemProgramError::InvalidAccountCompressionAuthority
        ))
    );

    let wrong_reg = TestAccounts {
        registered_program_pda: &fake_reg_pda,
        ..valid
    };
    assert_eq!(
        create_cpi_data_and_context(&wrong_reg, 0, 0, 0, 1, 0, None, &[]).err(),
        Some(ProgramError::from(SystemProgramError::InvalidRegisteredProgramPda))
    );
}

#[test]
fn test_group_owner_offsets() {
    let batched_tree_offset = 8
        + offset_of!(BatchedMerkleTreeMetadata, metadata)
        + offset_of!(MerkleTreeMetadata, access_metadata)
        + offset_of!(AccessMetadata, owner);
    let batched_queue_offset = 8
        + offset_of!(BatchedQueueMetadata, metadata)
        + offset_of!(QueueMetadata, access_metadata)
        + offset_of!(AccessMetadata, owner);
    let state_v1_offset = 8
        + offset_of!(StateMerkleTreeAccount, metadata)
        + offset_of!(MerkleTreeMetadata, access_metadata)
        + offset_of!(AccessMetadata, owner);
    let address_v1_offset = 8
        + offset_of!(AddressMerkleTreeAccount, metadata)
        + offset_of!(MerkleTreeMetadata, access_metadata)
        + offset_of!(AccessMetadata, owner);
    let queue_v1_offset = 8
        + offset_of!(QueueAccount, metadata)
        + offset_of!(QueueMetadata, access_metadata)
        + offset_of!(AccessMetadata, owner);

    assert_eq!(batched_tree_offset, 16);
    assert_eq!(batched_queue_offset, 8);
    assert_eq!(state_v1_offset, 8);
    assert_eq!(address_v1_offset, 8);
    assert_eq!(queue_v1_offset, 8);
}

#[test]
fn test_check_group_owner() {
    let cases = [
        (BatchedMerkleTreeAccount::LIGHT_DISCRIMINATOR, 16usize),
        (BatchedQueueAccount::LIGHT_DISCRIMINATOR, 8),
        (STATE_MERKLE_TREE_ACCOUNT_DISCRIMINATOR, 8),
        (ADDRESS_MERKLE_TREE_ACCOUNT_DISCRIMINATOR, 8),
        (QUEUE_ACCOUNT_DISCRIMINATOR, 8),
    ];

    for (disc, offset) in cases {
        let mut data = vec![0u8; offset + 32];
        data.get_mut(..8).unwrap().copy_from_slice(&disc);
        data.get_mut(offset..offset + 32)
            .unwrap()
            .copy_from_slice(&GROUP_AUTHORITY_PDA);
        assert_eq!(check_group_owner(disc, &data), Ok(()));

        // Wrong group owner is rejected.
        data.get_mut(offset..offset + 32)
            .unwrap()
            .copy_from_slice(&[1u8; 32]);
        assert_eq!(
            check_group_owner(disc, &data),
            Err(SystemProgramError::InvalidGroupAuthority)
        );

        // Truncated data is rejected without panicking.
        assert_eq!(
            check_group_owner(disc, data.get(..offset + 31).unwrap()),
            Err(SystemProgramError::InvalidGroupAuthority)
        );
    }

    // Unknown discriminator passes through to AcpAccount::Unknown().
    assert_eq!(check_group_owner([0xFF; 8], &[0u8; 8]), Ok(()));
}

#[test]
fn test_invoke_withdrawal_only() {
    let encode = |ix: &InstructionDataInvoke| -> Vec<u8> {
        let payload = ix.try_to_vec().unwrap();
        let mut bytes = (payload.len() as u32).to_le_bytes().to_vec();
        bytes.extend_from_slice(&payload);
        bytes
    };
    let withdrawal_only = Err(ProgramError::from(SystemProgramError::WithdrawalOnly));

    // Compress SOL is rejected.
    let compress = InstructionDataInvoke {
        is_compress: true,
        compress_or_decompress_lamports: Some(100),
        ..Default::default()
    };
    assert_eq!(
        light_system_program_pinocchio::invoke(&[], &encode(&compress)),
        withdrawal_only
    );

    // No decompression (transfer) is rejected.
    let no_decompress = InstructionDataInvoke {
        is_compress: false,
        compress_or_decompress_lamports: None,
        ..Default::default()
    };
    assert_eq!(
        light_system_program_pinocchio::invoke(&[], &encode(&no_decompress)),
        withdrawal_only
    );

    // Partial decompression with compressed output is rejected.
    let with_output = InstructionDataInvoke {
        is_compress: false,
        compress_or_decompress_lamports: Some(100),
        output_compressed_accounts: vec![OutputCompressedAccountWithPackedContext::default()],
        ..Default::default()
    };
    assert_eq!(
        light_system_program_pinocchio::invoke(&[], &encode(&with_output)),
        withdrawal_only
    );

    // Decompression with new address creation is rejected.
    let with_new_address = InstructionDataInvoke {
        is_compress: false,
        compress_or_decompress_lamports: Some(100),
        new_address_params: vec![NewAddressParamsPacked::default()],
        ..Default::default()
    };
    assert_eq!(
        light_system_program_pinocchio::invoke(&[], &encode(&with_new_address)),
        withdrawal_only
    );

    // Pure decompression passes the withdrawal-only gate (fails downstream on dummy accounts).
    let valid_decompress = InstructionDataInvoke {
        is_compress: false,
        compress_or_decompress_lamports: Some(100),
        ..Default::default()
    };
    let dummy_accounts: Vec<AccountInfo> = (0..9)
        .map(|_| get_account_info(pubkey_unique(), Pubkey::default(), false, false, false, vec![]))
        .collect();
    let res = light_system_program_pinocchio::invoke(&dummy_accounts, &encode(&valid_decompress));
    assert!(res.is_err());
    assert_ne!(res, withdrawal_only);
}

#[test]
fn test_invoke_cpi_disallows_sol_compression_and_decompression() {
    let fee_payer = get_account_info(
        pubkey_unique(),
        Pubkey::default(),
        true,
        true,
        false,
        vec![],
    );
    let authority = get_account_info(
        pubkey_unique(),
        Pubkey::default(),
        true,
        false,
        false,
        vec![],
    );
    let acp_auth = get_account_info(
        ACCOUNT_COMPRESSION_AUTHORITY_PDA,
        Pubkey::default(),
        false,
        false,
        false,
        vec![],
    );
    let reg_pda = get_account_info(
        REGISTERED_PROGRAM_PDA,
        ACCOUNT_COMPRESSION_PROGRAM_ID,
        false,
        false,
        false,
        vec![],
    );
    let make_accounts = || TestAccounts {
        fee_payer: &fee_payer,
        authority: &authority,
        account_compression_authority: &acp_auth,
        registered_program_pda: &reg_pda,
    };

    let allowed_program = ALLOWED_INVOKING_PROGRAMS[0];
    let withdrawal_only = Err(ProgramError::from(SystemProgramError::WithdrawalOnly));
    let not_allowed = Err(ProgramError::from(
        SystemProgramError::InvokingProgramNotAllowed,
    ));

    // Legacy InvokeCpi: compress, decompress, is_compress flag, and cpi-context write with lamports are rejected.
    for (is_compress, lamports, cpi_context) in [
        (true, Some(100), None),
        (false, Some(100), None),
        (false, Some(0), None),
        (true, None, None),
        (
            false,
            Some(100),
            Some(CompressedCpiContext {
                first_set_context: true,
                set_context: false,
                cpi_context_account_index: 0,
            }),
        ),
    ] {
        let bytes = InstructionDataInvokeCpi {
            is_compress,
            compress_or_decompress_lamports: lamports,
            cpi_context,
            ..Default::default()
        }
        .try_to_vec()
        .unwrap();
        let (ix, _) = ZInstructionDataInvokeCpi::zero_copy_at(&bytes).unwrap();
        assert_eq!(
            process_invoke_cpi::<false, _, _>(allowed_program, make_accounts(), ix, &[]),
            withdrawal_only
        );
    }

    // Legacy InvokeCpi without SOL deposit/withdrawal passes the gate (fails downstream on signer check).
    {
        let bytes = InstructionDataInvokeCpi::default().try_to_vec().unwrap();
        let (ix, _) = ZInstructionDataInvokeCpi::zero_copy_at(&bytes).unwrap();
        assert_eq!(
            process_invoke_cpi::<false, _, _>(pubkey_unique(), make_accounts(), ix, &[]),
            not_allowed
        );
        let (ix, _) = ZInstructionDataInvokeCpi::zero_copy_at(&bytes).unwrap();
        let res = process_invoke_cpi::<false, _, _>(allowed_program, make_accounts(), ix, &[]);
        assert_eq!(
            res,
            Err(ProgramError::from(SystemProgramError::CpiSignerCheckFailed))
        );
    }

    // InvokeCpiWithReadOnly: compress and decompress are rejected; 0 lamports passes the gate.
    for (is_compress, lamports) in [(true, 100u64), (false, 100u64)] {
        let bytes = InstructionDataInvokeCpiWithReadOnly {
            invoking_program_id: allowed_program.into(),
            is_compress,
            compress_or_decompress_lamports: lamports,
            ..Default::default()
        }
        .try_to_vec()
        .unwrap();
        let (ix, _) = InstructionDataInvokeCpiWithReadOnly::zero_copy_at(&bytes).unwrap();
        assert_eq!(
            process_invoke_cpi::<true, _, _>(allowed_program, make_accounts(), ix, &[]),
            withdrawal_only
        );
    }
    {
        let bytes = InstructionDataInvokeCpiWithReadOnly {
            invoking_program_id: allowed_program.into(),
            is_compress: false,
            compress_or_decompress_lamports: 0,
            output_compressed_accounts: vec![
                OutputCompressedAccountWithPackedContext::default();
                MAX_OUTPUT_ACCOUNTS + 1
            ],
            ..Default::default()
        }
        .try_to_vec()
        .unwrap();
        let (ix, _) = InstructionDataInvokeCpiWithReadOnly::zero_copy_at(&bytes).unwrap();
        assert_eq!(
            process_invoke_cpi::<true, _, _>(allowed_program, make_accounts(), ix, &[]),
            Err(ProgramError::from(
                SystemProgramError::TooManyOutputAccounts
            ))
        );
    }

    // InvokeCpiWithAccountInfo: compress, decompress, and is_compress flag are rejected; 0 lamports passes the gate.
    for (is_compress, lamports) in [(true, 100u64), (false, 100u64), (true, 0u64)] {
        let bytes = InstructionDataInvokeCpiWithAccountInfo {
            invoking_program_id: allowed_program.into(),
            is_compress,
            compress_or_decompress_lamports: lamports,
            ..Default::default()
        }
        .try_to_vec()
        .unwrap();
        let (ix, _) = InstructionDataInvokeCpiWithAccountInfo::zero_copy_at(&bytes).unwrap();
        assert_eq!(
            process_invoke_cpi::<true, _, _>(allowed_program, make_accounts(), ix, &[]),
            withdrawal_only
        );
    }
    {
        let bytes = InstructionDataInvokeCpiWithAccountInfo {
            invoking_program_id: allowed_program.into(),
            is_compress: false,
            compress_or_decompress_lamports: 0,
            account_infos: vec![
                CompressedAccountInfo {
                    output: Some(OutAccountInfo::default()),
                    ..Default::default()
                };
                MAX_OUTPUT_ACCOUNTS + 1
            ],
            ..Default::default()
        }
        .try_to_vec()
        .unwrap();
        let (ix, _) = InstructionDataInvokeCpiWithAccountInfo::zero_copy_at(&bytes).unwrap();
        assert_eq!(
            process_invoke_cpi::<true, _, _>(allowed_program, make_accounts(), ix, &[]),
            Err(ProgramError::from(
                SystemProgramError::TooManyOutputAccounts
            ))
        );
    }
}
