
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ApiStatusCode {
    Ok,
    Accepted,
    BadRequest,
    Unauthorized,
    TwoFactor,
    Forbidden,
    NotFound,
    MethodNotAllowed,
    TooManyRequests,
    InternalServerError,
    Unknown(i32),
}

impl ApiStatusCode {
    pub fn from_code(code: i32) -> Self {
        match code {
            0 | 200 => Self::Ok,
            202 => Self::Accepted,
            400 => Self::BadRequest,
            401 => Self::Unauthorized,
            402 => Self::TwoFactor,
            403 => Self::Forbidden,
            404 => Self::NotFound,
            405 => Self::MethodNotAllowed,
            429 => Self::TooManyRequests,
            500 => Self::InternalServerError,
            other => Self::Unknown(other),
        }
    }

    pub fn as_i32(self) -> i32 {
        match self {
            Self::Ok => 200,
            Self::Accepted => 202,
            Self::BadRequest => 400,
            Self::Unauthorized => 401,
            Self::TwoFactor => 402,
            Self::Forbidden => 403,
            Self::NotFound => 404,
            Self::MethodNotAllowed => 405,
            Self::TooManyRequests => 429,
            Self::InternalServerError => 500,
            Self::Unknown(code) => code,
        }
    }

    pub fn is_success(self) -> bool {
        matches!(self, Self::Ok)
    }
}

impl From<i32> for ApiStatusCode {
    fn from(value: i32) -> Self {
        Self::from_code(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InternalErrorKind {
    NotImplement,
    NotSupport,
    RelativePath,
    MoveBetweenTwoStorages,
    UploadNotSupported,
    MetaNotFound,
    StorageNotFound,
    StreamIncomplete,
    StreamPeekFail,
    UnknownArchiveFormat,
    WrongArchivePassword,
    DriverExtractNotSupported,
    ObjectNotFound,
    NotFolder,
    NotFile,
    EmptyUsername,
    EmptyPassword,
    WrongPassword,
    DeleteAdminOrGuest,
    SearchNotAvailable,
    BuildIndexIsRunning,
    PermissionDenied,
    InvalidName,
    EmptyToken,
    LinkIsDir,
    ErrChangeDefaultRole,
    TooManyDevices,
    SessionInactive,
}

impl InternalErrorKind {
    pub fn from_message(message: &str) -> Option<Self> {
        let normalized = message.to_ascii_lowercase();
        const MAPPINGS: &[(&str, InternalErrorKind)] = &[
            (
                "upload not supported",
                InternalErrorKind::UploadNotSupported,
            ),
            (
                "driver extraction not supported",
                InternalErrorKind::DriverExtractNotSupported,
            ),
            ("not implement", InternalErrorKind::NotImplement),
            ("not support", InternalErrorKind::NotSupport),
            (
                "access using relative path is not allowed",
                InternalErrorKind::RelativePath,
            ),
            (
                "can't move files between two storages, try to copy",
                InternalErrorKind::MoveBetweenTwoStorages,
            ),
            ("meta not found", InternalErrorKind::MetaNotFound),
            ("storage not found", InternalErrorKind::StorageNotFound),
            (
                "upload/download stream incomplete, possible network issue",
                InternalErrorKind::StreamIncomplete,
            ),
            ("streampeekfail", InternalErrorKind::StreamPeekFail),
            (
                "unknown archive format",
                InternalErrorKind::UnknownArchiveFormat,
            ),
            (
                "wrong archive password",
                InternalErrorKind::WrongArchivePassword,
            ),
            ("object not found", InternalErrorKind::ObjectNotFound),
            ("not a folder", InternalErrorKind::NotFolder),
            ("not a file", InternalErrorKind::NotFile),
            ("username is empty", InternalErrorKind::EmptyUsername),
            ("password is empty", InternalErrorKind::EmptyPassword),
            ("password is incorrect", InternalErrorKind::WrongPassword),
            (
                "cannot delete admin or guest",
                InternalErrorKind::DeleteAdminOrGuest,
            ),
            (
                "search not available",
                InternalErrorKind::SearchNotAvailable,
            ),
            (
                "build index is running, please try later",
                InternalErrorKind::BuildIndexIsRunning,
            ),
            ("permission denied", InternalErrorKind::PermissionDenied),
            ("invalid file name", InternalErrorKind::InvalidName),
            ("empty token", InternalErrorKind::EmptyToken),
            ("link is dir", InternalErrorKind::LinkIsDir),
            (
                "cannot modify admin role",
                InternalErrorKind::ErrChangeDefaultRole,
            ),
            ("too many active devices", InternalErrorKind::TooManyDevices),
            ("session inactive", InternalErrorKind::SessionInactive),
        ];

        MAPPINGS
            .iter()
            .find_map(|(needle, kind)| normalized.contains(needle).then_some(*kind))
    }
}

pub type Result<T> = std::result::Result<T, ClientError>;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("invalid url: {0}")]
    Url(#[from] url::ParseError),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error(
        "json error at {method} {path}: {source}; request_body={request_body:?}; response_body={response_body:?}"
    )]
    Json {
        source: serde_json::Error,
        method: String,
        path: String,
        request_body: Option<String>,
        response_body: Option<String>,
    },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("http status {status}: {body}")]
    HttpStatus {
        status: reqwest::StatusCode,
        body: String,
    },
    #[error("alist api error {code:?}: {message}")]
    Api {
        code: ApiStatusCode,
        message: String,
        kind: Option<InternalErrorKind>,
        data: Value,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_status_code_maps_known_and_unknown_codes() {
        assert_eq!(ApiStatusCode::from_code(0), ApiStatusCode::Ok);
        assert_eq!(ApiStatusCode::from_code(200), ApiStatusCode::Ok);
        assert_eq!(ApiStatusCode::from_code(202), ApiStatusCode::Accepted);
        assert_eq!(ApiStatusCode::from_code(400), ApiStatusCode::BadRequest);
        assert_eq!(ApiStatusCode::from_code(401), ApiStatusCode::Unauthorized);
        assert_eq!(ApiStatusCode::from_code(402), ApiStatusCode::TwoFactor);
        assert_eq!(ApiStatusCode::from_code(403), ApiStatusCode::Forbidden);
        assert_eq!(ApiStatusCode::from_code(404), ApiStatusCode::NotFound);
        assert_eq!(
            ApiStatusCode::from_code(405),
            ApiStatusCode::MethodNotAllowed
        );
        assert_eq!(
            ApiStatusCode::from_code(429),
            ApiStatusCode::TooManyRequests
        );
        assert_eq!(
            ApiStatusCode::from_code(500),
            ApiStatusCode::InternalServerError
        );
        assert_eq!(ApiStatusCode::from_code(599), ApiStatusCode::Unknown(599));
        assert_eq!(ApiStatusCode::Forbidden.as_i32(), 403);
    }

    #[test]
    fn internal_error_kind_covers_alist_internal_errs_messages() {
        let cases = [
            ("not implement", InternalErrorKind::NotImplement),
            ("not support", InternalErrorKind::NotSupport),
            (
                "access using relative path is not allowed",
                InternalErrorKind::RelativePath,
            ),
            (
                "can't move files between two storages, try to copy",
                InternalErrorKind::MoveBetweenTwoStorages,
            ),
            (
                "upload not supported",
                InternalErrorKind::UploadNotSupported,
            ),
            ("meta not found", InternalErrorKind::MetaNotFound),
            ("storage not found", InternalErrorKind::StorageNotFound),
            (
                "upload/download stream incomplete, possible network issue",
                InternalErrorKind::StreamIncomplete,
            ),
            ("StreamPeekFail", InternalErrorKind::StreamPeekFail),
            (
                "unknown archive format",
                InternalErrorKind::UnknownArchiveFormat,
            ),
            (
                "wrong archive password",
                InternalErrorKind::WrongArchivePassword,
            ),
            (
                "driver extraction not supported",
                InternalErrorKind::DriverExtractNotSupported,
            ),
            ("object not found", InternalErrorKind::ObjectNotFound),
            ("not a folder", InternalErrorKind::NotFolder),
            ("not a file", InternalErrorKind::NotFile),
            ("username is empty", InternalErrorKind::EmptyUsername),
            ("password is empty", InternalErrorKind::EmptyPassword),
            ("password is incorrect", InternalErrorKind::WrongPassword),
            (
                "cannot delete admin or guest",
                InternalErrorKind::DeleteAdminOrGuest,
            ),
            (
                "search not available",
                InternalErrorKind::SearchNotAvailable,
            ),
            (
                "build index is running, please try later",
                InternalErrorKind::BuildIndexIsRunning,
            ),
            ("permission denied", InternalErrorKind::PermissionDenied),
            ("invalid file name", InternalErrorKind::InvalidName),
            ("empty token", InternalErrorKind::EmptyToken),
            ("link is dir", InternalErrorKind::LinkIsDir),
            (
                "cannot modify admin role",
                InternalErrorKind::ErrChangeDefaultRole,
            ),
            ("too many active devices", InternalErrorKind::TooManyDevices),
            ("session inactive", InternalErrorKind::SessionInactive),
        ];

        for (message, expected) in cases {
            assert_eq!(InternalErrorKind::from_message(message), Some(expected));
        }
    }
}
