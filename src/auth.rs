//! Browser-based Microsoft account sign-in for Minecraft Java.
//!
//! Uses the PKCE flow from mc-launcher-core. The refresh token is saved (encrypted,
//! see `session`) so the next start can sign in without the browser. Access tokens
//! are only ever held in memory.

use crate::session;
use mc_launcher_core::auth::microsoft_account::{
    authenticate_with_minecraft, authenticate_with_xbl, authenticate_with_xsts, complete_login,
    get_profile, get_secure_login_data,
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
const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";

#[derive(Clone)]
pub struct MicrosoftAccount {
    pub username: String,
    pub uuid: String,
    pub access_token: String,
    /// False when the sign-in could not be saved for next time.
    pub remembered: bool,
}

fn client_id() -> String {
    std::env::var("SWIFT_MSA_CLIENT_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CLIENT_ID.to_string())
}

/// Starts Microsoft sign-in in the system browser and validates the resulting
/// Minecraft Java profile through Microsoft, Xbox Live, XSTS, and Minecraft Services.
pub fn sign_in() -> Result<MicrosoftAccount, String> {
    let client_id = client_id();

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

    let remembered = session::save(&result.refresh_token).is_ok();
    if !remembered {
        // Never leave a previous account's sign-in behind.
        let _ = session::clear();
    }

    Ok(MicrosoftAccount {
        username: result.name,
        uuid: result.id,
        access_token: result.access_token,
        remembered,
    })
}

/// Signs in again with the saved refresh token. `Ok(None)` means nothing is saved.
///
/// The saved sign-in is deleted only when Microsoft rejects it, so being offline or
/// an outage does not sign anyone out.
pub fn restore() -> Result<Option<MicrosoftAccount>, String> {
    let Some(saved) = session::load() else { return Ok(None) };
    let (access_token, new_refresh_token) = refresh(&client_id(), &saved)?;
    // Save the replacement first, so a later failure cannot lose it.
    let remembered = match new_refresh_token {
        Some(token) => session::save(&token).is_ok(),
        None => true,
    };

    let retry = |e: String| format!("Could not restore your sign-in: {}", e);
    let xbl = authenticate_with_xbl(&access_token).map_err(|e| retry(e.to_string()))?;
    let user_hash = xbl.display_claims.xui.first()
        .map(|x| x.uhs.clone())
        .ok_or_else(|| retry("Xbox Live returned no user.".into()))?;
    let xsts = authenticate_with_xsts(&xbl.token).map_err(|e| retry(e.to_string()))?;
    let minecraft = authenticate_with_minecraft(&user_hash, &xsts.token).map_err(|e| retry(e.to_string()))?;
    let profile = get_profile(&minecraft.access_token).map_err(|e| retry(e.to_string()))?;
    if profile.name.trim().is_empty() || profile.id.trim().is_empty() || minecraft.access_token.is_empty() {
        return Err(retry("Minecraft did not return a usable Java profile.".into()));
    }

    Ok(Some(MicrosoftAccount {
        username: profile.name,
        uuid: profile.id,
        access_token: minecraft.access_token,
        remembered,
    }))
}

/// Trades a refresh token for a new access token (and usually a new refresh token).
fn refresh(client_id: &str, refresh_token: &str) -> Result<(String, Option<String>), String> {
    let response = ureq::post(TOKEN_URL)
        .timeout(Duration::from_secs(30))
        .send_form(&[
            ("client_id", client_id),
            ("scope", "XboxLive.signin offline_access"),
            ("refresh_token", refresh_token),
            ("grant_type", "refresh_token"),
        ]);
    match response {
        Ok(response) => {
            let body = response.into_string()
                .map_err(|e| format!("Could not restore your sign-in: {}", e))?;
            parse_tokens(&body)
        }
        Err(ureq::Error::Status(status, response)) => {
            if is_rejected(&response.into_string().unwrap_or_default()) {
                let _ = session::clear();
                Err("Your saved Microsoft sign-in has expired. Please sign in again.".into())
            } else {
                Err(format!("Could not restore your sign-in (Microsoft returned HTTP {}).", status))
            }
        }
        Err(e) => Err(format!("Could not reach Microsoft to restore your sign-in: {}", e)),
    }
}

fn parse_tokens(body: &str) -> Result<(String, Option<String>), String> {
    let json: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let text = |key: &str| json[key].as_str().filter(|v| !v.is_empty()).map(str::to_string);
    let access = text("access_token")
        .ok_or_else(|| "Could not restore your sign-in: Microsoft sent no access token.".to_string())?;
    Ok((access, text("refresh_token")))
}

/// `invalid_grant` is OAuth's answer for an expired or revoked refresh token.
fn is_rejected(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .map(|json| json["error"] == "invalid_grant")
        .unwrap_or(false)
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
            _ => {}
        }
    }

    if state.as_deref() != Some(expected_state) {
        return Err("Microsoft sign-in state did not match.".into());
    }
    if let Some(error) = oauth_error {
        return Err(format!("Microsoft sign-in was not completed ({})", error));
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

    #[test]
    fn only_invalid_grant_discards_the_saved_sign_in() {
        assert!(is_rejected(r#"{"error":"invalid_grant"}"#));
        assert!(!is_rejected(r#"{"error":"temporarily_unavailable"}"#));
        assert!(!is_rejected("<html>502</html>"));
        assert!(!is_rejected(""));
    }

    #[test]
    fn refresh_response_yields_the_rotated_token() {
        let (access, refresh) = parse_tokens(r#"{"access_token":"a","refresh_token":"r"}"#).unwrap();
        assert_eq!((access.as_str(), refresh.as_deref()), ("a", Some("r")));
        assert_eq!(parse_tokens(r#"{"access_token":"a"}"#).unwrap().1, None);
        assert!(parse_tokens("{}").is_err());
    }
}
