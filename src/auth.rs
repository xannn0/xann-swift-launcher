//! Browser-based Microsoft account sign-in for Minecraft Java.
 //!
 //! Uses the PKCE flow from mc-launcher-core. Tokens are deliberately kept in
 //! memory only in this first implementation; nothing secret is written to disk.

use mc_launcher_core::auth::microsoft_account::{
    complete_login, get_secure_login_data, parse_auth_code_url,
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

                let callback_url = format!("http://localhost:{}{}", port, target);
                if callback_url.contains("error=") {
                    let _ = browser_response(
                        &mut stream,
                        "Microsoft sign-in was not completed. You can close this tab and return to Swift Launcher.",
                    );
                    return Err("Microsoft sign-in was cancelled or denied.".into());
                }

                match parse_auth_code_url(&callback_url, Some(expected_state.clone())) {
                    Ok(code) => {
                        browser_response(
                            &mut stream,
                            "Microsoft sign-in received. You can close this tab and return to Swift Launcher.",
                        )
                        .map_err(|e| format!("Could not finish the browser sign-in response: {}", e))?;
                        break code;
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
