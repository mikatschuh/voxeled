use std::{
    fmt::Display,
    io::{self, ErrorKind},
    str::Utf8Error,
};

use toml::de::Error as TomlError;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    FileNotFound,
    Permission,
    Unknown,

    Toml { err: TomlError },
    Notify { err: notify::Error },
    Utf8,

    Logic { msg: String },

    UnknownKeys,
}

impl Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use Error::*;
        let string;
        write!(
            f,
            "{}",
            match self {
                FileNotFound => "the settings file was not found in the current directory",
                Permission => "the process didnt had the permission to access the settings file",
                Unknown => "an unknown error occured in the process",

                Toml { err } => err.message(),
                Notify { err } => {
                    string = err.to_string();
                    &string
                }
                Utf8 => "the config file contained an UTF-8 error",

                Logic { msg } => &msg,

                UnknownKeys => "the settings file did contain unknown keys",
            }
        )
    }
}

impl From<TomlError> for Error {
    fn from(value: TomlError) -> Self {
        Self::Toml { err: value }
    }
}

impl From<notify::Error> for Error {
    fn from(value: notify::Error) -> Self {
        Self::Notify { err: value }
    }
}

impl From<Utf8Error> for Error {
    fn from(_: Utf8Error) -> Self {
        Self::Utf8
    }
}

impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        match value.kind() {
            ErrorKind::NotFound => Error::FileNotFound,
            ErrorKind::PermissionDenied => Error::Permission,
            _ => Error::Unknown,
        }
    }
}
