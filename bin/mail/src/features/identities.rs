use super::transport::Account;
use crate::{entities::identity::Book, shared::data::data_dir};
use anyhow::{Context, Result};

pub(crate) fn book(account: &Account) -> Result<Book> {
    let owner = account.profile_key().or_else(|_| account.sender_key())?;
    Book::open(
        &data_dir()?,
        owner,
        account
            .sender_address()
            .context("Configure a sender address first")?,
    )
}
