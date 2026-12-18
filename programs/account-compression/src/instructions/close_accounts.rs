use anchor_lang::prelude::*;

use crate::errors::AccountCompressionErrorCode;

/// Only signer allowed to close accounts.
pub const CLOSE_ACCOUNTS_AUTHORITY: Pubkey =
    pubkey!("2kgbLowvCQuMWxDKbHUZAURycziuRrvmtTuDEYMGMRsj");

/// Accounts that can be closed.
pub const CLOSABLE_ACCOUNTS: [Pubkey; 4] = [
    // State Merkle tree.
    pubkey!("3mdzrtVofQU9jVhxw55zQEj4xLiNyv3Ypj3dZnt5CFTJ"),
    // Nullifier queue.
    pubkey!("EDJLaEHvCpmbpbmPRx618W8hP56ANHEuYJsRLcGmonu5"),
    // Registered program PDA.
    pubkey!("4oMGYWFfKHfHjLju8M75boN2gBEeKXpRFpBVqcTHMgcB"),
    // Group authority PDA.
    pubkey!("6WNuqKcLvsdTX66nEE41AQLtnXEvNVQupX6z5pFRsnhL"),
];

#[derive(Accounts)]
pub struct CloseAccounts<'info> {
    /// Receives the lamports of the closed accounts.
    #[account(
        mut,
        address = CLOSE_ACCOUNTS_AUTHORITY @ AccountCompressionErrorCode::InvalidAuthority
    )]
    pub authority: Signer<'info>,
}

/// Closes every remaining account. Each must be listed in
/// `CLOSABLE_ACCOUNTS` and owned by this program.
pub fn process_close_accounts<'info>(
    ctx: Context<'_, '_, '_, 'info, CloseAccounts<'info>>,
) -> Result<()> {
    let authority = ctx.accounts.authority.to_account_info();
    for account in ctx.remaining_accounts.iter() {
        if !CLOSABLE_ACCOUNTS.contains(account.key) || account.owner != &crate::ID {
            return err!(AccountCompressionErrorCode::InvalidAccount);
        }
        // Move all lamports to the authority, then hand the empty account
        // back to the system program.
        let lamports = account.lamports();
        let authority_lamports = authority
            .lamports()
            .checked_add(lamports)
            .ok_or(ProgramError::ArithmeticOverflow)?;
        **authority.try_borrow_mut_lamports()? = authority_lamports;
        **account.try_borrow_mut_lamports()? = 0;
        account.assign(&anchor_lang::system_program::ID);
        account.realloc(0, false)?;
    }
    Ok(())
}
