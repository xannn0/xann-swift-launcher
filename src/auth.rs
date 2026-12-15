//! Browser-based Microsoft account sign-in for Minecraft Java.
//!
//! Uses the PKCE flow from mc-launcher-core. Tokens are deliberately kept in
//! memory only in this first implementation; nothing secret is written to disk.

use mc_launcher_core::auth::microsoft_account::{
    authenticate_with_xbl, authenticate_with_xsts, get_authorization_token, get_profile,
    get_secure_login_data,
};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

/// Public client ID previously used while configuring Swift's Microsoft login.
/// It is not a client secret and is safe to ship in a desktop application.
const DEFAULT_CLIENT_ID: &str = "e9e33ce6-840f-4472-b0af-23a3a7c3b705";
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

    let listener = TcpListener::bind(("127.0.0.1", 0))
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

    let auth_code = wait_for_callback(&listener, &expected_state, Instant::now() + SIGN_IN_TIMEOUT)?;

    let (username, uuid, access_token) = complete_login_with_diagnostics(
        &client_id,
        &redirect_uri,
        &auth_code,
        &code_verifier,
    )
    .map_err(|message| format!("Minecraft account verification failed: {}", message))?;

    if username.trim().is_empty() || uuid.trim().is_empty() || access_token.trim().is_empty() {
        return Err("Microsoft sign-in completed, but Minecraft did not return a usable Java profile.".into());
    }

    Ok(MicrosoftAccount { username, uuid, access_token })
}

/// Waits for the browser to be redirected back with the authorization code.
fn wait_for_callback(listener: &TcpListener, expected_state: &str, deadline: Instant) -> Result<String, String> {
    loop {
        if Instant::now() >= deadline {
            return Err("Microsoft sign-in timed out. Please try again.".into());
        }

        match listener.accept() {
            Ok((mut stream, _)) => {
                // On Windows a socket accepted from a non-blocking listener is itself
                // non-blocking, so the browser's request would fail to read and be dropped.
                stream.set_nonblocking(false)
                    .map_err(|e| format!("Could not configure the sign-in connection: {}", e))?;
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

                match parse_callback_target(target, expected_state) {
                    Ok(code) => {
                        browser_response(
                            &mut stream,
                            "Microsoft sign-in received. You can close this tab and return to Swift Launcher.",
                        )
                        .map_err(|e| format!("Could not finish the browser sign-in response: {}", e))?;
                        return Ok(code);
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
    }
}

/// Runs the Xbox-to-Minecraft exchange while preserving Minecraft Services'
/// actual HTTP error response. mc-launcher-core 0.1.2 attempts to decode every
/// response as a success struct, which hides useful 4xx/5xx service errors.
fn complete_login_with_diagnostics(
    client_id: &str,
    redirect_uri: &str,
    auth_code: &str,
    code_verifier: &str,
) -> Result<(String, String, String), String> {
    let oauth = get_authorization_token(
        client_id, None, redirect_uri, auth_code, Some(code_verifier),
    ).map_err(|e| format!("Microsoft OAuth token exchange failed: {}", e))?;

    let xbox = authenticate_with_xbl(&oauth.access_token)
        .map_err(|e| format!("Xbox Live authentication failed: {}", e))?;
    let user_hash = xbox.display_claims.xui.first()
        .map(|claim| claim.uhs.as_str())
        .ok_or_else(|| "Xbox Live did not return a user hash.".to_string())?;

    let xsts = authenticate_with_xsts(&xbox.token)
        .map_err(|e| format!("Xbox security-token authorization failed: {}", e))?;

    let request_body = serde_json::json!({
        "identityToken": format!("XBL3.0 x={};{}", user_hash, xsts.token),
    });
    let response = ureq::post("https://api.minecraftservices.com/authentication/login_with_xbox")
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .set("User-Agent", "SwiftLauncher")
        .send_string(&request_body.to_string());

    let response_text = match response {
        Ok(response) => response.into_string()
            .map_err(|e| format!("Could not read Minecraft Services response: {}", e))?,
        Err(ureq::Error::Status(status, response)) => {
            let body = response.into_string().unwrap_or_default();
            return Err(format!(
                "Minecraft Services rejected the Xbox token (HTTP {}). {}",
                status,
                summarize_service_error(&body),
            ));
        }
        Err(error) => return Err(format!("Could not contact Minecraft Services: {}", error)),
    };

    let payload: serde_json::Value = serde_json::from_str(&response_text)
        .map_err(|e| format!("Minecraft Services returned invalid JSON: {}", e))?;
    let minecraft_token = payload.get("access_token")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!(
            "Minecraft Services response did not contain an access token. {}",
            summarize_service_error(&response_text),
        ))?;

    let profile = get_profile(minecraft_token)
        .map_err(|e| format!("Minecraft profile lookup failed: {}", e))?;
    if profile.error.as_deref() == Some("NOT_FOUND") {
        return Err("This Microsoft account does not have a Minecraft Java profile. Sign in with the account that owns Minecraft: Java Edition.".into());
    }

    Ok((profile.name, profile.id, minecraft_token.to_string()))
}

/// Extracts only non-secret diagnostic fields; never displays tokens or request data.
fn summarize_service_error(body: &str) -> String {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        let text: String = body.chars().filter(|c| !c.is_control()).take(220).collect();
        return if text.is_empty() { "The service did not provide an error description.".into() } else { text };
    };
    let mut details = Vec::new();
    for key in ["error", "errorMessage", "error_description", "errorType", "developerMessage", "message"] {
        if let Some(value) = value.get(key).and_then(serde_json::Value::as_str) {
            if !value.trim().is_empty() && !details.iter().any(|item: &String| item == value) {
                details.push(value.chars().take(160).collect::<String>());
            }
        }
    }
    if details.is_empty() {
        "The service returned an error response without a recognized description.".into()
    } else {
        details.join(" — ")
    }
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

    fn browser_visit(port: u16, target: &str) -> String {
        use std::io::Read;
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(stream, "GET {} HTTP/1.1\r\nHost: localhost\r\n\r\n", target).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    #[test]
    fn callback_server_returns_the_code_and_ignores_stray_requests() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap(); // as in sign_in()
        let port = listener.local_addr().unwrap().port();
        let browser = thread::spawn(move || {
            let favicon = browser_visit(port, "/favicon.ico");
            let real = browser_visit(port, "/?code=the%2Fcode&state=expected");
            (favicon, real)
        });
        let code = wait_for_callback(&listener, "expected", Instant::now() + Duration::from_secs(20)).unwrap();
        assert_eq!(code, "the/code");
        let (favicon, real) = browser.join().unwrap();
        assert!(favicon.contains("not the Swift Launcher sign-in response"));
        assert!(real.contains("Microsoft sign-in received"));
    }

    #[test]
    fn callback_server_reports_denial_and_times_out() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let browser = thread::spawn(move || browser_visit(port, "/?error=access_denied&state=s"));
        let error = wait_for_callback(&listener, "s", Instant::now() + Duration::from_secs(20)).unwrap_err();
        assert!(error.starts_with("Microsoft sign-in was not completed"));
        browser.join().unwrap();
        assert!(wait_for_callback(&listener, "s", Instant::now()).unwrap_err().contains("timed out"));
    }
}
