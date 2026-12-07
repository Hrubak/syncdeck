# SharePoint setup

Syncdeck uploads to SharePoint Online through Microsoft Graph, using an app registration in your
Entra ID tenant. You need one registration per tenant. It takes about five minutes and an
account that can create app registrations, plus an admin for app-only access.

## 1. Create the app registration

1. Go to **Entra admin center → Identity → Applications → App registrations → New registration**.
2. **Name:** `Syncdeck` (any name).
3. **Supported account types:** *Accounts in this organizational directory only*.
4. **Redirect URI:** leave empty for now. Select **Register**.
5. Copy the **Application (client) ID** and the **Directory (tenant) ID** from the overview page.

## 2a. Signed-in user (recommended)

Uploads run as the person who signs in, with that person's SharePoint permissions.

1. **Authentication → Add a platform → Mobile and desktop applications.**
   Add the custom redirect URI `http://localhost` (no port: Entra accepts any port for localhost,
   and Syncdeck picks a free one for each sign-in).
2. **Authentication → Advanced settings → Allow public client flows: Yes.** Save.
3. **API permissions → Add a permission → Microsoft Graph → Delegated permissions:**
   - `Files.ReadWrite.All`
   - `Sites.Read.All`
   - `User.Read` (usually already there)

   These do not need admin consent by default. If your tenant restricts user consent, an admin
   selects **Grant admin consent**.

## 2b. App-only (unattended, all sites)

Uploads run as the app, with no user involved. Use this for scheduled jobs on a server.

1. **API permissions → Microsoft Graph → Application permissions → `Sites.ReadWrite.All`**,
   then **Grant admin consent**.
   To limit the app to specific sites, use `Sites.Selected` instead and grant the app write access
   to each site (see Microsoft's documentation for `Sites.Selected`).
2. **Certificates & secrets → New client secret.** Copy the secret *value* right away; it is
   shown once. Note its expiry date: uploads stop working when it expires.

## 3. Add the connection in Syncdeck

1. In a job, select the **cloud button** next to the destination.
2. **Add connection:** a name, the tenant ID (or `contoso.onmicrosoft.com`), the client ID, and the
   authentication type. For app-only, paste the client secret.
3. **Sign in** (signed-in user): your browser opens the Microsoft sign-in page. After you sign in,
   the tab says you can close it. **Test secret** (app-only) checks the secret.
4. Search for the site or paste its URL, pick the library, browse to the folder (or create one)
   and select **Use this folder**.

Then save the job and run a preview.

## What v1 does and does not do

- **Upload only.** A SharePoint folder can be the destination, not the source. No download and
  no two-way sync.
- **Copy** uploads new and changed files and never deletes. **Mirror** also deletes items that exist
  only in SharePoint; they go to the site's recycle bin (kept 93 days by default).
- **The first preview reads the whole library** (Graph delta on the library root). Later runs read
  only the changes. A library with hundreds of thousands of items takes a few minutes the first
  time.
- **Edits made in SharePoint are kept** as long as the local file is unchanged since Syncdeck
  uploaded it. This is what stops Office files from re-uploading every run (see
  [troubleshooting](troubleshooting.md#office-files)). When the local file changes, it overwrites the
  SharePoint copy (a new version in SharePoint's version history).
- **Junctions and symbolic links in the source are not followed.**
- NTFS permissions and attributes are not copied; files take the library's permissions.

See also: [auth.md](auth.md) for where credentials are kept, and
[troubleshooting.md](troubleshooting.md).
