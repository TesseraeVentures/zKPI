//! The token program, as this program uses it: read a mint and a token account, make a token
//! account at one of the program's own addresses, and move tokens.
//!
//! The mint may be under the token program or under Token-2022, and must be plain: a mint
//! account of exactly the base size, with no extension. A transfer fee or a transfer hook would
//! make what arrives differ from what was sent, and every amount here is counted exactly.

use crate::error::PerpsError;
use pinocchio::cpi::{invoke_signed, Signer};
use pinocchio::error::ProgramError;
use pinocchio::instruction::{InstructionAccount, InstructionView};
use pinocchio::{AccountView, Address, ProgramResult};

/// The token program ("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA").
pub const TOKEN_PROGRAM_ID: Address = Address::new_from_array([
    0x06, 0xdd, 0xf6, 0xe1, 0xd7, 0x65, 0xa1, 0x93, 0xd9, 0xcb, 0xe1, 0x46, 0xce, 0xeb, 0x79, 0xac,
    0x1c, 0xb4, 0x85, 0xed, 0x5f, 0x5b, 0x37, 0x91, 0x3a, 0x8c, 0xf5, 0x85, 0x7e, 0xff, 0x00, 0xa9,
]);
/// Token-2022 ("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb").
pub const TOKEN_2022_PROGRAM_ID: Address = Address::new_from_array([
    0x06, 0xdd, 0xf6, 0xe1, 0xee, 0x75, 0x8f, 0xde, 0x18, 0x42, 0x5d, 0xbc, 0xe4, 0x6c, 0xcd, 0xda,
    0xb6, 0x1a, 0xfc, 0x4d, 0x83, 0xb9, 0x0d, 0x27, 0xfe, 0xbd, 0xf9, 0x28, 0xd8, 0xa1, 0x8b, 0xfc,
]);

/// The size of a mint with no extension, and of a token account with none.
pub const MINT_LEN: usize = 82;
pub const ACCOUNT_LEN: usize = 165;

const ACCOUNT_MINT: usize = 0;
const ACCOUNT_OWNER: usize = 32;
const ACCOUNT_AMOUNT: usize = 64;
const ACCOUNT_STATE: usize = 108;
const MINT_INITIALIZED: usize = 45;

fn bad() -> ProgramError {
    PerpsError::BadTokenAccount.into()
}

/// A plain mint under one of the two token programs.
pub fn check_mint(mint: &AccountView, token_program: &AccountView) -> ProgramResult {
    let program = token_program.address();
    if program != &TOKEN_PROGRAM_ID && program != &TOKEN_2022_PROGRAM_ID {
        return Err(PerpsError::BadMint.into());
    }
    if !mint.owned_by(program) {
        return Err(PerpsError::BadMint.into());
    }
    let d = mint.try_borrow()?;
    if d.len() != MINT_LEN || d[MINT_INITIALIZED] != 1 {
        return Err(PerpsError::BadMint.into());
    }
    Ok(())
}

/// A token account of `mint` under `token_program`, initialized and not frozen. Returns the key
/// that owns its tokens and the amount it holds.
pub fn read(
    account: &AccountView,
    token_program: &[u8; 32],
    mint: &[u8; 32],
) -> Result<([u8; 32], u64), ProgramError> {
    if !account.owned_by(&Address::new_from_array(*token_program)) {
        return Err(bad());
    }
    let d = account.try_borrow()?;
    if d.len() != ACCOUNT_LEN
        || d[ACCOUNT_STATE] != 1
        || &d[ACCOUNT_MINT..ACCOUNT_MINT + 32] != mint
    {
        return Err(bad());
    }
    let owner = d[ACCOUNT_OWNER..ACCOUNT_OWNER + 32]
        .try_into()
        .expect("32 bytes");
    let amount = u64::from_le_bytes(
        d[ACCOUNT_AMOUNT..ACCOUNT_AMOUNT + 8]
            .try_into()
            .expect("8 bytes"),
    );
    Ok((owner, amount))
}

/// What a token account holds, as the rules count money.
pub fn balance(
    account: &AccountView,
    token_program: &[u8; 32],
    mint: &[u8; 32],
) -> Result<i64, ProgramError> {
    i64::try_from(read(account, token_program, mint)?.1)
        .map_err(|_| PerpsError::MoneyOverflow.into())
}

/// A token account whose tokens `owner` holds: where a trader, a maker or a keeper is paid.
pub fn check_owned_by(
    account: &AccountView,
    token_program: &[u8; 32],
    mint: &[u8; 32],
    owner: &[u8; 32],
) -> ProgramResult {
    if &read(account, token_program, mint)?.0 != owner {
        return Err(bad());
    }
    Ok(())
}

/// Initializes `account`, already created with [`ACCOUNT_LEN`] bytes under the token program,
/// as a token account of `mint` whose tokens `owner` holds (InitializeAccount3).
pub fn initialize(
    token_program: &AccountView,
    account: &AccountView,
    mint: &AccountView,
    owner: &Address,
) -> ProgramResult {
    let mut data = [0u8; 33];
    data[0] = 18;
    data[1..33].copy_from_slice(owner.as_ref());
    let accounts = [
        InstructionAccount::writable(account.address()),
        InstructionAccount::readonly(mint.address()),
    ];
    let ix = InstructionView {
        program_id: token_program.address(),
        data: &data,
        accounts: &accounts,
    };
    invoke_signed(&ix, &[account, mint], &[])
}

/// Moves `amount` from `source` to `destination`. `authority` holds the source's tokens: a
/// signer of the transaction when `signers` is empty, and otherwise one of the program's own
/// addresses, signed for with its seeds. Nothing is sent for an amount of zero.
pub fn transfer(
    token_program: &AccountView,
    source: &AccountView,
    destination: &AccountView,
    authority: &AccountView,
    amount: i64,
    signers: &[Signer],
) -> ProgramResult {
    if amount == 0 {
        return Ok(());
    }
    let amount = u64::try_from(amount).map_err(|_| ProgramError::from(PerpsError::BadAmount))?;
    let mut data = [0u8; 9];
    data[0] = 3;
    data[1..9].copy_from_slice(&amount.to_le_bytes());
    let accounts = [
        InstructionAccount::writable(source.address()),
        InstructionAccount::writable(destination.address()),
        InstructionAccount::readonly_signer(authority.address()),
    ];
    let ix = InstructionView {
        program_id: token_program.address(),
        data: &data,
        accounts: &accounts,
    };
    invoke_signed(&ix, &[source, destination, authority], signers)
}
