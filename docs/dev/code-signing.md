# Code signing

What is signed today, and how to switch Windows signing on.

| Platform | State | Effect for the person installing |
|---|---|---|
| Windows | Signed with Azure Artifact Signing once the setup below is done; unsigned until then | Unsigned: SmartScreen warns, and antivirus programs may remove the installer (Microsoft Defender did this to 0.16.3). Signed: the publisher's name is shown; SmartScreen may still warn until the signature has built up a reputation |
| macOS | Ad-hoc signed, not notarized | Gatekeeper asks for *Open Anyway* once |
| Linux | Not applicable | |

Separate from this, every update bundle is signed with the updater key (`docs/dev/releasing.md`).
That signature is what the app checks before it installs an update; code signing is what the
operating system checks.

## How the Windows build signs

`release.yml`, job **Build (Windows)**:

1. **Set up Windows code signing** runs only when the repository variable `AZURE_SIGNING_ENDPOINT`
   is set. It installs a pinned `artifact-signing-cli` and adds a `signCommand` to the build's
   `--config`. With the variable empty the step warns and the build is unsigned, as before.
2. Tauri calls that command for the app, the installers and the uninstaller, then writes the
   updater signatures, so `latest.json` and the `.sig` files cover the signed files.
3. **Check the Windows installers are signed** fails the build unless every `.exe` and `.msi` has a
   valid signature with a timestamp. The certificates last three days; the timestamp is what keeps
   a signature valid after that.

The release check then reports the signatures of the published installers, and fails a release
whose installers are unsigned when the release before it was signed.

Local builds, pull requests and the end-to-end tests never sign and never see the credentials.

## One-time setup

In Azure (the account owner does this; it needs a government ID):

1. An Azure subscription whose billing account type is **Individual**, with the legal name and
   sold-to address exactly as on the ID. Individual developers must be in the United States or
   Canada.
2. Register the `Microsoft.CodeSigning` resource provider and create an **Artifact Signing
   account** (Basic). Note its region's endpoint, for example `https://eus.codesigning.azure.net`.
3. Give yourself the **Artifact Signing Identity Verifier** role on the account, then create a
   **Public Trust** identity validation request for an individual and complete the ID check.
4. Create a **Public Trust** certificate profile that uses the validated identity.
5. Create an app registration (Microsoft Entra ID) with a client secret, and give it the
   certificate profile signer role on the certificate profile, and nothing else.

Microsoft's steps: <https://learn.microsoft.com/azure/artifact-signing/quickstart>.

In GitHub (Settings › Secrets and variables › Actions):

| Kind | Name | Value |
|---|---|---|
| Repository variable | `AZURE_SIGNING_ENDPOINT` | The account's endpoint URL. Setting this switches signing on |
| Repository variable | `AZURE_SIGNING_ACCOUNT` | The Artifact Signing account name |
| Repository variable | `AZURE_SIGNING_CERTIFICATE_PROFILE` | The certificate profile name |
| Secret of the `release` environment | `AZURE_CLIENT_ID` | The app registration's client ID |
| Secret of the `release` environment | `AZURE_TENANT_ID` | The directory (tenant) ID |
| Secret of the `release` environment | `AZURE_CLIENT_SECRET` | The app registration's client secret |

The secrets live in the `release` environment, beside the updater key, so only the approved
release build can read them. The client secret expires on the date chosen in Azure: renew it
before then, or the Windows build fails at the signing step.

## The first signed release

1. Tag a pre-release (`v<version>-rc.1`) and let it build. The Windows job must pass **Check the
   Windows installers are signed**.
2. Download the installer on a Windows computer: Properties › Digital Signatures shows the
   publisher, and installing over the previous version keeps the company files.
3. Then update the wording that says the Windows build is unsigned: `site/index.html`, the
   Windows part of the README's code signing note, and the changelog entry for that release.

## Turning it off

Delete the repository variable `AZURE_SIGNING_ENDPOINT`. The next build is unsigned and the release
check fails it, because the release before was signed; that is deliberate. An unsigned release
after signed ones would bring the warnings back for everyone who updates.
