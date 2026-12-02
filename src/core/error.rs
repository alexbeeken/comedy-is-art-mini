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
        let page = ErrorPage {
            status: self.status,
            message: self.message,
        };
        // The `themed_error_pages` middleware re-renders this with the active theme.
        let body = page.html(&crate::core::theme::ActiveTheme::default());
        let mut res = (self.status, Html(body)).into_response();
        res.extensions_mut().insert(page);
        res
    }
}

/// An HTML error page waiting for the active theme (see `app::themed_error_pages`).
#[derive(Clone, Debug)]
pub struct ErrorPage {
    pub status: StatusCode,
    pub message: String,
}

impl ErrorPage {
    pub fn html(&self, theme: &crate::core::theme::ActiveTheme) -> String {
        let title = self.status.canonical_reason().unwrap_or("Error");
        format!(
            "<!doctype html><html lang=\"en\" data-theme=\"{name}\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <title>{title}</title><link rel=\"icon\" type=\"image/svg+xml\" href=\"{icon}\">\
             <link rel=\"stylesheet\" href=\"{css}\">\
             <link rel=\"stylesheet\" href=\"{theme_css}\"></head>\
             <body data-ui=\"site\" data-ui-kind=\"region\" data-variant=\"error\">\
             <main class=\"post\" data-ui=\"main\" data-ui-kind=\"region\">\
             <h1 class=\"dt\" data-ui=\"page-header\" data-ui-kind=\"region\">{title}</h1>\
             <p data-ui=\"paragraph\" data-ui-kind=\"shared\">{msg}</p>\
             <p data-ui=\"paragraph\" data-ui-kind=\"shared\"><a href=\"/\" data-ui=\"link\" data-ui-kind=\"shared\">Home</a></p>\
             </main></body></html>",
            name = theme.name,
            icon = crate::core::page::asset("favicon.svg"),
            css = crate::core::page::asset("css/base.css"),
            theme_css = theme.css_url(),
            msg = escape(&self.message),
        )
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
