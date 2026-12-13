//! The admin panel: static files compiled into the binary, served with a
//! strict Content Security Policy (no inline code, same origin only).

use axum::Router;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;

const INDEX: &str = include_str!("../../../web/index.html");
const SCRIPT: &str = include_str!("../../../web/app.js");
const STYLE: &str = include_str!("../../../web/app.css");
/// The panel's typefaces (SIL Open Font License, licences next to them).
const SANS: &[u8] = include_bytes!("../../../web/fonts/figtree.woff2");
const MONO: &[u8] = include_bytes!("../../../web/fonts/martian-mono.woff2");
/// The panel's icon, with an ICO fallback (16, 32 and 48 px) for browsers
/// without SVG icons and a full-bleed PNG for iOS home screens.
const ICON_SVG: &str = include_str!("../../../web/favicon.svg");
const ICON_ICO: &[u8] = include_bytes!("../../../web/favicon.ico");
const ICON_TOUCH: &[u8] = include_bytes!("../../../web/apple-touch-icon.png");
/// The client's installer (`curl -fsSL <bus>/install.sh | sh`).
const INSTALL: &str = include_str!("../../../web/install.sh");

/// The installer, pinned to this bus's version: a client of the same
/// release.
fn installer() -> String {
    INSTALL.replace("@VERSION@", env!("CARGO_PKG_VERSION"))
}

/// Content Security Policy of every panel response.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
     connect-src 'self'; img-src 'self' data:; font-src 'self'; base-uri 'none'; form-action 'self'; \
     frame-ancestors 'none'";

fn asset<B: IntoResponse>(content_type: &'static str, body: B) -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CONTENT_SECURITY_POLICY, CSP),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_FRAME_OPTIONS, "DENY"),
            // Assets change with the binary; always revalidate.
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
}

/// Routes of the panel.
pub fn router<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(
            "/",
            get(|| async { asset("text/html; charset=utf-8", INDEX) }),
        )
        .route(
            "/app.js",
            get(|| async { asset("text/javascript; charset=utf-8", SCRIPT) }),
        )
        .route(
            "/app.css",
            get(|| async { asset("text/css; charset=utf-8", STYLE) }),
        )
        .route(
            "/fonts/figtree.woff2",
            get(|| async { asset("font/woff2", SANS) }),
        )
        .route(
            "/fonts/martian-mono.woff2",
            get(|| async { asset("font/woff2", MONO) }),
        )
        // Open to anyone: a machine runs it before it has any credential.
        .route(
            "/install.sh",
            get(|| async { asset("text/x-shellscript; charset=utf-8", installer()) }),
        )
        .route(
            "/favicon.svg",
            get(|| async { asset("image/svg+xml", ICON_SVG) }),
        )
        .route(
            "/favicon.ico",
            get(|| async { asset("image/x-icon", ICON_ICO) }),
        )
        .route(
            "/apple-touch-icon.png",
            get(|| async { asset("image/png", ICON_TOUCH) }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installer_is_pinned_to_this_version_and_knows_every_released_platform() {
        let script = installer();
        assert!(!script.contains("@VERSION@"));
        assert!(script.contains(&format!("v{}", env!("CARGO_PKG_VERSION"))));
        let status = std::process::Command::new("sh")
            .args(["-n", "-c", &script])
            .status()
            .unwrap();
        assert!(status.success(), "install.sh is not valid sh");
        // Every archive the release publishes is one the script can pick.
        let release = include_str!("../../../../../.github/workflows/release.yml");
        let mut targets: Vec<&str> = release
            .split("target: ")
            .skip(1)
            .filter_map(|rest| rest.split([',', ' ', '\n']).next())
            .filter(|t| t.contains('-'))
            .collect();
        targets.extend(
            release
                .split("TARGET: ")
                .skip(1)
                .filter_map(|r| r.split_whitespace().next()),
        );
        assert!(targets.len() >= 3, "{targets:?}");
        for target in targets {
            assert!(
                script.contains(&format!("target={target} ")),
                "install.sh misses {target}"
            );
        }
    }

    #[tokio::test]
    async fn the_panel_serves_its_icons() {
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        for (path, link) in [
            (
                "/favicon.svg",
                r#"<link rel="icon" href="/favicon.svg" type="image/svg+xml">"#,
            ),
            (
                "/favicon.ico",
                r#"<link rel="icon" href="/favicon.ico" sizes="16x16 32x32 48x48">"#,
            ),
            (
                "/apple-touch-icon.png",
                r#"<link rel="apple-touch-icon" href="/apple-touch-icon.png">"#,
            ),
        ] {
            assert!(INDEX.contains(link), "index.html lacks {link}");
            let req = axum::http::Request::get(path)
                .body(axum::body::Body::empty())
                .unwrap();
            let resp = router::<()>().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), axum::http::StatusCode::OK, "{path}");
            let body = resp.into_body().collect().await.unwrap().to_bytes();
            let magic: &[u8] = match path {
                "/favicon.svg" => b"<svg ",
                "/favicon.ico" => &[0, 0, 1, 0],
                _ => b"\x89PNG",
            };
            assert!(body.starts_with(magic), "{path} is not what it says");
        }
        // The icon is plain shapes: nothing for the CSP to load or run.
        for banned in [
            "<script",
            "<style",
            "style=",
            "href",
            "<image",
            "<foreignObject",
        ] {
            assert!(!ICON_SVG.contains(banned), "favicon.svg has {banned}");
        }
    }

    #[test]
    fn the_panel_has_no_inline_code_or_external_resources() {
        // No external resource in the markup or the styles (the script
        // only shows local URLs in snippets and calls same-origin paths).
        assert!(!INDEX.contains("http:") && !INDEX.contains("https:"));
        // The stylesheet embeds its icons as data: URLs (whose SVG carries
        // an xmlns URL), loads only the panel's own fonts and imports nothing.
        assert!(!STYLE.contains("@import"));
        for (i, _) in STYLE.match_indices("url(") {
            let arg = STYLE[i + 4..].trim_start_matches(['\'', '"']);
            assert!(
                arg.starts_with("data:") || arg.starts_with("/fonts/"),
                "app.css loads {}",
                arg.chars().take(40).collect::<String>()
            );
        }
        for banned in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "eval(",
            "document.write",
            "new Function",
        ] {
            assert!(!SCRIPT.contains(banned), "app.js uses {banned}");
        }
        assert!(SCRIPT.contains(r#"new EventSource("/api/v1/admin/events")"#));
        // Scripts and styles only come from files (the CSP forbids inline).
        assert!(!INDEX.contains("<script>") && !INDEX.contains("<style"));
        assert!(INDEX.contains(r#"<script src="/app.js" defer></script>"#));
        for handler in ["onclick=", "onsubmit=", "onload=", "onerror=", "onchange="] {
            assert!(!INDEX.contains(handler), "inline handler {handler}");
        }
    }
}
