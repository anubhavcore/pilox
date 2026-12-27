# Giving Pilox away

Pilox is free and open source (GPL-3.0). Whoever passes on a built Pilox passes on the licence texts with it
(`THIRD-PARTY-NOTICES.txt`, made by `scripts\package.ps1`) and says where its source code is.

## The Microsoft Store

The Store signs the package itself, so no certificate has to be bought, and nobody sees a warning. An
individual developer account is free since September 2025 (Microsoft says in nearly 200 markets, without
naming them).

1. **Account** (you, about 15 minutes): start at https://storedeveloper.microsoft.com, the only way in without
   a fee. "Get started for free", "Individual developer", sign in with a personal Microsoft account, show an
   ID and take a selfie with your phone.
2. **Name** (you): Partner Center > Apps and games > New product > MSIX or PWA app > reserve "Pilox".
3. **Identity** (you): Product management > Product identity shows three values. Then:
   `scripts\store.ps1 -Name <Package/Identity/Name> -Publisher '<Package/Identity/Publisher>' -PublisherName '<Publisher display name>'`
   makes `target\store\Pilox_1.0.0.0_x64.msix`. They are kept in `packaging\store\identity.json` for the next time.
4. **Privacy policy** (you): fill in your name and e-mail in `packaging\store\PRIVACY.md` and put it on any
   public page (GitHub Pages and Google Sites are free). The Store wants its address for every desktop program.
5. **Submission**: upload the package, set the price to free, answer the age questions, copy the texts from
   `packaging\store\LISTING.md`, add screenshots.
6. **Updates**: raise the version in `Cargo.toml` (1.0.1, 1.1.0 ...), run `scripts\store.ps1`, upload again.

What may be questioned: rule 10.2.8 forbids undocumented ways to change Windows' settings. Pilox uses a few
undocumented calls (the default sound device, dark menus), and its dock hides the taskbar at the user's
request. If the Store refuses one of them, that part can be left out of the Store version.

What the Store version does differently (`src/platform/package.rs`): its data lies in the package's folder and
goes with it; "Start with Windows" is Windows' own switch; Night Light opens Windows' page; no
administrator prompt anywhere (the firewall rule comes with the package); the clipboard history is off until
the user switches it on.

## The download: PiloxSetup.exe

`powershell -ExecutionPolicy Bypass -File scripts\package.ps1` builds Pilox and makes
`target\package\PiloxSetup.exe`: one file, no administrator rights, removable in Windows' Settings › Apps.
Unsigned it works, but Windows SmartScreen warns whoever downloads it ("Windows protected your PC"; More info
> Run anyway).

Ways to sign it:

- **SignPath Foundation** signs for free, for projects with an open source licence, public code and an automatic
  build. The publisher shown is SignPath Foundation.
- **An OV certificate** costs about 150 to 300 dollars a year. The warning still fades only with time, for the
  dearer EV certificates too since 2024.
- **Azure Artifact Signing** (about 10 dollars a month) takes individuals from the USA and Canada only.
- A **self-made certificate** is free and useless here: no other PC trusts it.

With a certificate: `scripts\package.ps1 -Thumbprint <its SHA-1>` or `-Pfx <file>`.

---

# Notification mirror setup (manual, owner only)

`Windows.UI.Notifications.Management.UserNotificationListener` only works for a process with
package identity. Pilox is an unpackaged exe, so the notification mirror reports
"Unavailable, needs setup" until this is done. Nothing in the build or the scripts registers
anything, creates a certificate or trusts one.

What is here:

- `AppxManifest.xml`: a sparse package ("package with external location") that points at
  `target\release\pilox.exe` and declares the `userNotificationListener` capability.
- `register.ps1`: packs, signs and registers it. It refuses to run without `-IUnderstand`.

Steps (each one is the owner's decision):

1. Obtain a code-signing certificate whose subject equals `Publisher` in `AppxManifest.xml`
   (`CN=Pilox Local`, or edit both) and decide yourself whether to trust its root.
2. Install the Windows SDK tools that provide `makeappx.exe` and `signtool.exe`.
3. Add the identity element shown in the header of `register.ps1` to `app.manifest` and rebuild.
4. Run `register.ps1 -IUnderstand -Pfx <file> -SdkBin <dir>`.
5. Start Pilox, allow notification access when Windows asks (Settings > Privacy & security >
   Notifications), and open the Notifications tab.

Undo: `Get-AppxPackage Pilox.Island | Remove-AppxPackage`, then remove the identity element
from `app.manifest`.
