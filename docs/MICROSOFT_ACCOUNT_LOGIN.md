# Microsoft account sign-in

Swift Launcher uses the system browser for Microsoft sign-in. The desktop flow uses an OAuth authorization code with PKCE and a temporary loopback callback on `localhost`.

## What the first implementation does

1. Opens the Microsoft sign-in page in the default browser.
2. Receives the authorization response on a temporary local-only listener.
3. Validates the OAuth state and PKCE verifier.
4. Completes Microsoft, Xbox Live, XSTS, and Minecraft Services authentication.
5. Fetches the Minecraft Java profile. Sign-in is rejected when Minecraft Services reports that the account has no Java profile.
6. Keeps the Minecraft access token in memory so the Play button can launch using the authenticated profile.
7. Saves the Microsoft refresh token in the operating system's secure credential store (Windows Credential Manager, macOS Keychain) so the login survives closing the launcher.

## Staying signed in

When Swift Launcher opens, it looks for the saved refresh token and exchanges it for a fresh Microsoft token, then repeats the Xbox Live, XSTS, and Minecraft Services steps. No browser window opens. Microsoft rotates the refresh token on every use, so the newest one is saved each time.

- **Sign out** deletes the saved token.
- If Microsoft rejects the saved token (expired, revoked, or the password changed), it is deleted and the normal sign-in button is shown.
- If the computer is offline, the saved token is kept and the launcher tries again next time.
- Only accounts that were verified as owning Minecraft Java are remembered.

The access token and refresh token are never written to settings.json or logs. On Linux there is no credential-store backend, so the login is not remembered there.

## Microsoft app registration

The current default public client ID is the one previously configured for Swift Launcher. To use a different app registration, set the `SWIFT_MSA_CLIENT_ID` environment variable to its Application (client) ID.

The app registration must support personal Microsoft accounts, use a **Mobile and desktop applications** platform redirect of `http://localhost`, and allow the public-client authorization-code flow. Do not create or embed a client secret in this desktop app. The library sends users through the Microsoft consumer-account authority and requests the Xbox Live sign-in scope needed for Minecraft authentication.

If the browser returns an app-registration or permission error, confirm the supported account types and localhost desktop redirect URI in the app registration before trying again.

## Important distinction

This verifies a Minecraft Java profile with Minecraft Services; it is not just a Microsoft email/password sign-in. A Microsoft account that can sign into Microsoft services but does not own Minecraft Java Edition will not be accepted as a playable Minecraft account.
