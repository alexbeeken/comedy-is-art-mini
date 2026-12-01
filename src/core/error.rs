//! Errors for handlers. `ApiError` renders `{"error": "..."}`; `PageError` renders a
//! small HTML page. Both convert from database and template errors (500, logged).

use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::Json;

pub type ApiResult<T> = Result<T, ApiError>;
pub type PageResult<T = Response> = Result<T, PageError>;

macro_rules! error_type {
    ($name:ident) => {
        #[derive(Debug)]
        pub struct $name {
            pub status: StatusCode,
            pub message: String,
        }

        impl $name {
            pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
                Self {
                    status,
                    message: message.into(),
                }
            }
            /// 400
            pub fn bad_request(message: impl Into<String>) -> Self {
                Self::new(StatusCode::BAD_REQUEST, message)
            }
            /// 401
            pub fn unauthorized() -> Self {
                Self::new(StatusCode::UNAUTHORIZED, "Please sign in.")
            }
            /// 403
            pub fn forbidden() -> Self {
                Self::new(StatusCode::FORBIDDEN, "You do not have access to this.")
            }
            /// 404
            pub fn not_found() -> Self {
                Self::new(StatusCode::NOT_FOUND, "Not found.")
            }
            /// 409
            pub fn conflict(message: impl Into<String>) -> Self {
                Self::new(StatusCode::CONFLICT, message)
            }
            /// 422 (validation failures)
            pub fn invalid(message: impl Into<String>) -> Self {
                Self::new(StatusCode::UNPROCESSABLE_ENTITY, message)
            }
            /// 501, used by stubs.
            pub fn not_built() -> Self {
                Self::new(StatusCode::NOT_IMPLEMENTED, "Not built yet.")
            }
            /// 500. Logs `detail` (never pass secrets) and hides it from the client.
            pub fn internal(detail: impl std::fmt::Display) -> Self {
                eprintln!("internal error: {detail}");
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong.")
            }
        }

        impl From<rusqlite::Error> for $name {
            fn from(e: rusqlite::Error) -> Self {
                if matches!(e, rusqlite::Error::QueryReturnedNoRows) {
                    return Self::not_found();
                }
                Self::internal(e)
            }
        }

        impl From<askama::Error> for $name {
            fn from(e: askama::Error) -> Self {
                Self::internal(e)
            }
        }
    };
}

error_type!(ApiError);
error_type!(PageError);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({ "error": self.message })),
        )
            .into_response()
    }
}

impl From<ApiError> for PageError {
    fn from(e: ApiError) -> Self {
        PageError::new(e.status, e.message)
    }
}

impl IntoResponse for PageError {
    fn into_response(self) -> Response {
        let title = self.status.canonical_reason().unwrap_or("Error");
        let body = format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <title>{title}</title><link rel=\"stylesheet\" href=\"{css}\"></head>\
             <body><main class=\"post\"><h1 class=\"dt\">{title}</h1><p>{msg}</p>\
             <p><a href=\"/\">Home</a></p></main></body></html>",
            css = crate::core::page::asset("css/base.css"),
            msg = escape(&self.message),
        );
        (self.status, Html(body)).into_response()
    }
}

/// Minimal HTML escaping for text placed in markup outside templates.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}
