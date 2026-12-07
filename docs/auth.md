# Authentication and stored credentials

## What is stored where

| What | Where |
|---|---|
| Connection settings (name, tenant, client ID, auth type, signed-in account name) | `%APPDATA%\com.syncdeck.app\sharepoint.db` |
| Refresh token (signed-in user) | Windows Credential Manager, `Syncdeck/SharePoint/<connection id>/refresh-token#0`, `#1`, … |
| Client secret (app-only) | Windows Credential Manager, `Syncdeck/SharePoint/<connection id>/client-secret#0`, … |
| Access tokens | Memory only (about one hour) |

Credential Manager entries hold at most 2,560 bytes, and Entra refresh tokens can be longer, so a
value is split over numbered entries (`#0`, `#1`, …). The entries are *generic credentials* with
local-machine persistence, readable only by your Windows account. View or delete them in
**Control Panel → Credential Manager → Windows Credentials**.

Removing a connection in Syncdeck deletes its Credential Manager entries. A connection that a job
still uses cannot be removed.

## Signed-in user

Syncdeck uses the OAuth 2.0 authorization code flow with PKCE, as a public client:

1. It opens a one-time listener on `127.0.0.1` with a random port and opens your browser at
   `login.microsoftonline.com` with redirect URI `http://localhost:<port>`.
2. You sign in (MFA and Conditional Access apply as usual). Entra redirects back to the listener.
3. Syncdeck exchanges the code for tokens and stores the refresh token.

Requested scopes: `offline_access openid profile User.Read Sites.Read.All Files.ReadWrite.All`.

Refresh tokens rotate: every refresh stores the new one. A refresh token expires after 90 days
without use, or earlier if your tenant's policies say so (password reset, session revocation,
sign-in frequency). Then runs fail with "Sign in again" and you sign in from the picker.

Scheduled jobs use the stored refresh token, so they keep working while nobody is signed in to
Syncdeck, as long as the token stays valid.

## App-only

Client credentials flow with the stored client secret and scope
`https://graph.microsoft.com/.default`. No user, no refresh token. When the secret expires,
create a new one in the app registration and save it in the connection.

## Rotating or revoking

- **Revoke a user's sign-in:** remove the connection in Syncdeck, or revoke the user's sessions in
  Entra.
- **Revoke the app:** delete the client secret or the app registration.
