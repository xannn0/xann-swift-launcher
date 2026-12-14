# Microsoft account sign-in

Swift Launcher uses the system browser for Microsoft sign-in. The desktop flow uses an OAuth authorization code with PKCE and a temporary loopback callback on `localhost`.

## What sign-in does

1. Opens the Microsoft sign-in page in the default browser.
2. Receives the authorization response on a temporary local-only listener.
3. Validates the OAuth state and PKCE verifier.
4. Completes Microsoft, Xbox Live, XSTS, and Minecraft Services authentication.
5. Fetches the Minecraft Java profile. Sign-in is rejected when Minecraft Services reports that the account has no Java profile.
6. Keeps the Minecraft access token in memory so the Play button can launch using the authenticated profile.

## Staying signed in

The Microsoft refresh token is saved to `%APPDATA%\SwiftLauncher\account.bin`, encrypted with Windows DPAPI so that only the same Windows user can read it. At startup Swift Launcher uses it to sign in again without opening the browser. **Sign out** and uninstalling delete the file. If Microsoft rejects the token, the file is deleted and you sign in again; network errors leave it in place.

Access tokens are never written to disk or logs. Builds for other systems do not save the sign-in.

## Microsoft app registration

The current default public client ID is the one previously configured for Swift Launcher. To use a different app registration, set the `SWIFT_MSA_CLIENT_ID` environment variable to its Application (client) ID.

The app registration must support personal Microsoft accounts, use a **Mobile and desktop applications** platform redirect of `http://localhost`, and allow the public-client authorization-code flow. Do not create or embed a client secret in this desktop app. The library sends users through the Microsoft consumer-account authority and requests the Xbox Live sign-in scope needed for Minecraft authentication.

If the browser returns an app-registration or permission error, confirm the supported account types and localhost desktop redirect URI in the app registration before trying again.

## Important distinction

This verifies a Minecraft Java profile with Minecraft Services; it is not just a Microsoft email/password sign-in. A Microsoft account that can sign into Microsoft services but does not own Minecraft Java Edition will not be accepted as a playable Minecraft account.
