pub mod channels;
pub mod checks;
pub mod deliveries;
pub mod projects;
pub mod reports;
pub mod settings;

pub const MAX_NAME: usize = 80;

#[derive(Debug, PartialEq, Eq)]
pub enum Saved {
    Id(i64),
    NameTaken,
    TooMany,
    Gone,
}

fn invalid(column: usize, value: i64) -> rusqlite::Error {
    rusqlite::Error::IntegralValueOutOfRange(column, value)
}

#[cfg(test)]
mod channels_tests;
#[cfg(test)]
mod checks_tests;
#[cfg(test)]
mod deliveries_tests;
#[cfg(test)]
mod migrations_tests;
#[cfg(test)]
mod plans_tests;
#[cfg(test)]
mod projects_tests;
#[cfg(test)]
mod reports_tests;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
pub mod support_tests;
