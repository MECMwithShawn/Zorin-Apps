# Code signing

Unsigned installers make Windows SmartScreen warn ("Windows protected your PC"). On PCs with **Smart App Control**
turned on, Windows blocks them outright, with no "Run anyway". Signing fixes both, and it's what makes sharing
Axentra apps with other people practical.

## What's ready

`scripts/sign.ps1` signs any files you give it, using whatever is set up in `%APPDATA%\Axentra\signing.json`.
Command's `build.ps1` already calls it for `AxentraCommand.exe` and for the Setup it builds, and the other
apps' build scripts can call the same script. When there's no `signing.json`, it prints a note and the build
carries on unsigned, as it does today.

## What you need to do (once)

Only you can do these, because they involve your identity, an account and payment.

### Option A: Azure Trusted Signing (recommended)

This is Microsoft's own signing service. It's a monthly subscription, and its certificates are trusted by
SmartScreen and Smart App Control from the first download. Check Microsoft's current eligibility rules for
individual developers when you sign up.

1. In the Azure portal, create a **Trusted Signing account** and complete **identity validation** (individual or
   organization).
2. Create a **certificate profile** (Public Trust).
3. Give your Azure user the **Trusted Signing Certificate Profile Signer** role on that account.
4. Install the signing tools on this PC: the Windows SDK's *Signing Tools*, and Microsoft's **Trusted Signing
   Client Tools** (they provide `Azure.CodeSigning.Dlib.dll`).
5. Write `metadata.json` next to the dlib:
   ```json
   { "Endpoint": "https://<region>.codesigning.azure.net", "CodeSigningAccountName": "<account>", "CertificateProfileName": "<profile>" }
   ```
6. Sign in once with `az login`.
7. Create `%APPDATA%\Axentra\signing.json`:
   ```json
   { "kind": "trusted-signing", "dlib": "C:\\path\\to\\Azure.CodeSigning.Dlib.dll", "metadata": "C:\\path\\to\\metadata.json" }
   ```

### Option B: A code-signing certificate you buy

A standard or EV certificate from a certificate authority, usually on a hardware token. Once it's in the Windows
certificate store, create:

```json
{ "kind": "certificate", "thumbprint": "<certificate SHA-1 thumbprint>" }
```

## After signing is set up

- Run `build.ps1`. Each signed file prints `Signed <file> (<publisher>)`, and the script checks the signature.
- The checksums change once files are signed, so publish the signed build's checksums in the release notes.
- Update each product's `security/virustotal.md` "Code signing" section with the publisher name.
- Inno Setup's uninstaller (`unins000.exe`) is only signed if the `.iss` sets `SignTool=` with
  `SignedUninstaller=yes`. Add that once signing works, using the same command as `sign.ps1`.
