//! Browser-based Microsoft account sign-in for Minecraft Java.
//!
//! Uses the PKCE flow from mc-launcher-core. Tokens are deliberately kept in
//! memory only in this first implementation; nothing secret is written to disk.

use mc_launcher_core::auth::microsoft_account::{
    complete_login, get_secure_login_data,
};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

/// Public client ID previously used while configuring Swift's Microsoft login.
/// It is not a client secret and is safe to ship in a desktop application.
const DEFAULT_CLIENT_ID: &str = "c44b4083-3bb0-49c1-b47d-974e53cbdf3c";
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone)]
pub struct MicrosoftAccount {
    pub username: String,
    pub uuid: String,
    pub access_token: String,
}

/// Starts Microsoft sign-in in the system browser and validates the resulting
/// Minecraft Java profile through Microsoft, Xbox Live, XSTS, and Minecraft Services.
pub fn sign_in() -> Result<MicrosoftAccount, String> {
    let client_id = std::env::var("SWIFT_MSA_CLIENT_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CLIENT_ID.to_string());

    let listener = TcpListener::bind(("localhost", 0))
        .map_err(|e| format!("Could not start the local Microsoft sign-in listener: {}", e))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("Could not configure the sign-in listener: {}", e))?;

    let port = listener
        .local_addr()
        .map_err(|e| format!("Could not read the sign-in listener address: {}", e))?
        .port();
    // Microsoft desktop app registrations support localhost loopback redirects
    // with a dynamically assigned port.
    let redirect_uri = format!("http://localhost:{}", port);
    let (login_url, expected_state, code_verifier) =
        get_secure_login_data(&client_id, &redirect_uri, None);

    open_browser(&login_url)
        .map_err(|e| format!("Could not open your browser for Microsoft sign-in: {}", e))?;

    let deadline = Instant::now() + SIGN_IN_TIMEOUT;
    let auth_code = loop {
        if Instant::now() >= deadline {
            return Err("Microsoft sign-in timed out. Please try again.".into());
        }

        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut reader = BufReader::new(
                    stream.try_clone().map_err(|e| format!("Could not read the sign-in response: {}", e))?
                );
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                let mut parts = request_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let target = parts.next().unwrap_or("");
                if method != "GET" || !target.starts_with('/') {
                    continue;
                }

                match parse_callback_target(target, &expected_state) {
                    Ok(code) => {
                        browser_response(
                            &mut stream,
                            "Microsoft sign-in received. You can close this tab and return to Swift Launcher.",
                        )
                        .map_err(|e| format!("Could not finish the browser sign-in response: {}", e))?;
                        break code;
                    }
                    Err(error) if error.starts_with("Microsoft sign-in was not completed") => {
                        let _ = browser_response(
                            &mut stream,
                            "Microsoft sign-in was not completed. You can close this tab and return to Swift Launcher.",
                        );
                        return Err(error);
                    }
                    Err(_) => {
                        // Ignore unrelated local requests (for example a browser favicon request).
                        let _ = browser_response(
                            &mut stream,
                            "This is not the Swift Launcher sign-in response. Return to the sign-in tab.",
                        );
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                return Err(format!("Could not receive the Microsoft sign-in response: {}", e));
            }
        }
    };

    let result = complete_login(
        &client_id,
        None,
        &redirect_uri,
        &auth_code,
        Some(&code_verifier),
    )
    .map_err(|e| {
        let message = e.to_string();
        if message.contains("not own minecraft") {
            "This Microsoft account does not have a Minecraft Java profile. Sign in with the account that owns Minecraft: Java Edition.".to_string()
        } else if message.contains("Azure App not permitted") {
            "Microsoft rejected this app registration. Check that the app allows personal Microsoft accounts and has the localhost desktop redirect configured.".to_string()
        } else {
            format!("Minecraft account verification failed: {}", message)
        }
    })?;

    if result.name.trim().is_empty()
        || result.id.trim().is_empty()
        || result.access_token.trim().is_empty()
    {
        return Err("Microsoft sign-in completed, but Minecraft did not return a usable Java profile.".into());
    }

    Ok(MicrosoftAccount {
        username: result.name,
        uuid: result.id,
        access_token: result.access_token,
    })
}

fn parse_callback_target(target: &str, expected_state: &str) -> Result<String, String> {
    let (path, query) = target.split_once('?')
        .ok_or_else(|| "Missing sign-in query string.".to_string())?;
    if path != "/" {
        return Err("Unexpected local callback path.".into());
    }

    let mut code: Option<String> = None;
    let mut state: Option<String> = None;
    let mut oauth_error: Option<String> = None;
    let mut oauth_error_description: Option<String> = None;
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else { continue };
        let key = decode_query_component(key)?;
        let value = decode_query_component(value)?;
        match key.as_str() {
            "code" => {
                if code.replace(value).is_some() {
                    return Err("Duplicate authorization code in callback.".into());
                }
            }
            "state" => {
                if state.replace(value).is_some() {
                    return Err("Duplicate state in callback.".into());
                }
            }
            "error" => {
                if oauth_error.replace(value).is_some() {
                    return Err("Duplicate OAuth error in callback.".into());
                }
            }
            "error_description" => {
                if oauth_error_description.replace(value).is_some() {
                    return Err("Duplicate OAuth error description in callback.".into());
                }
            }
            _ => {}
        }
    }

    if state.as_deref() != Some(expected_state) {
        return Err("Microsoft sign-in state did not match.".into());
    }
    if let Some(error) = oauth_error {
        let detail = oauth_error_description.unwrap_or_default();
        let detail: String = detail.chars().take(240).collect();
        if detail.is_empty() {
            return Err(format!("Microsoft sign-in was not completed ({})", error));
        }
        return Err(format!("Microsoft sign-in was not completed ({}): {}", error, detail));
    }
    code.filter(|value| !value.is_empty())
        .ok_or_else(|| "Microsoft callback did not include an authorization code.".into())
}

fn decode_query_component(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err("Invalid percent-encoding in Microsoft callback.".into());
                }
                let high = hex_value(bytes[index + 1])
                    .ok_or_else(|| "Invalid percent-encoding in Microsoft callback.".to_string())?;
                let low = hex_value(bytes[index + 2])
                    .ok_or_else(|| "Invalid percent-encoding in Microsoft callback.".to_string())?;
                decoded.push((high << 4) | low);
                index += 3;
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(decoded)
        .map_err(|_| "Microsoft callback contained invalid UTF-8.".into())
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn browser_response(stream: &mut TcpStream, message: &str) -> std::io::Result<()> {
    // Fixed local-only HTML; no query strings, auth codes, or tokens are reflected.
    let body = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Swift Launcher</title></head><body style=\"font-family:Segoe UI,Arial,sans-serif;background:#11151b;color:#e7eaf0;padding:48px\"><h2>Swift Launcher</h2><p>{}</p></body></html>",
        message
    );
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.as_bytes().len(),
        body
    )?;
    stream.flush()
}

#[cfg(target_os = "windows")]
fn open_browser(url: &str) -> std::io::Result<()> {
    Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn()
        .map(|_| ())
}

#[cfg(target_os = "macos")]
fn open_browser(url: &str) -> std::io::Result<()> {
    Command::new("open").arg(url).spawn().map(|_| ())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_browser(url: &str) -> std::io::Result<()> {
    Command::new("xdg-open").arg(url).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_requires_matching_state_and_decodes_code() {
        let code = parse_callback_target(
            "/?code=abc%2F123%2Bxyz&state=expected",
            "expected",
        ).unwrap();
        assert_eq!(code, "abc/123+xyz");
    }

    #[test]
    fn callback_rejects_state_mismatch() {
        assert!(parse_callback_target(
            "/?code=abc&state=wrong",
            "expected",
        ).is_err());
    }

    #[test]
    fn callback_surfaces_oauth_denial_after_state_check() {
        let error = parse_callback_target(
            "/?error=access_denied&state=expected",
            "expected",
        ).unwrap_err();
        assert!(error.starts_with("Microsoft sign-in was not completed"));
    }
}
