# ChessPilot Android — Automated Release Guide

ChessPilot uses a single unified GitHub Actions workflow ([`.github/workflows/android-release.yml`](.github/workflows/android-release.yml)) to build, test, verify, and publish **Android APK** releases automatically (APK-only, Stockfish-only).

## Triggers

| Event | What happens |
| --- | --- |
| Push to `main` or `master` | Builds APKs, runs Rust + Flutter + Android tests, verifies signatures/metadata, and uploads APKs as a GitHub Actions artifact (no official release created). |
| Push a version tag (`v*`, e.g. `v3.4.1`) | Builds, tests, signs (if secrets are configured), generates `SHA256SUMS.txt`, `build-info.txt`, and release notes, and automatically publishes a GitHub Release. |
| Manual dispatch | **Actions → Android APK Release → Run workflow**. Toggle `publish_release` to create a GitHub Release on demand. |

Duplicate releases for an existing tag are skipped automatically.

## Publishing a Release

```bash
git tag v3.4.1
git push origin v3.4.1
```

GitHub Actions automatically uploads:
- `ChessPilot-v3.4.1-release.apk` (universal APK)
- `ChessPilot-v3.4.1-arm64.apk` (recommended for modern phones)
- `ChessPilot-v3.4.1-armv7.apk` (32-bit ARM)
- `ChessPilot-v3.4.1-x86_64.apk` (emulators / x86-64 devices)
- `ChessPilot-v3.4.1-debug-arm64.apk` (optional debug build)
- `SHA256SUMS.txt`
- `build-info.txt`

## Signing Secrets (Optional, Recommended for Production Releases)

Configure these secrets in **GitHub → Settings → Secrets and variables → Actions**:

| Secret | Description |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | Base64-encoded `.jks` or `.keystore` file |
| `ANDROID_KEYSTORE_PASSWORD` | Keystore password |
| `ANDROID_KEY_ALIAS` | Signing key alias |
| `ANDROID_KEY_PASSWORD` | Key password |

To encode an existing keystore without committing it:
```bash
# Linux / macOS
base64 -w 0 release.keystore > keystore.b64

# PowerShell (Windows)
[Convert]::ToBase64String([IO.File]::ReadAllBytes("release.keystore")) | Set-Content keystore.b64
```

- Signing material is decoded to `$RUNNER_TEMP/release.keystore`, written to a temporary `key.properties` with mode `0600`, and deleted in an `if: always()` cleanup step.
- If any signing secret is missing, the workflow falls back cleanly to development signing, labels the build as **development-signed**, and marks any tag release as a **pre-release**.
- Never commit `.jks`, `.keystore`, or `key.properties` files to Git (already excluded in `.gitignore`).

After creating those 4 secrets on GitHub, replace the `Configure APK signing` step in `.github/workflows/android-release.yml` with:

```yaml
      - name: Configure APK signing
        id: signing
        shell: bash
        env:
          KEYSTORE_B64: ${{ secrets.ANDROID_KEYSTORE_BASE64 }}
          KEYSTORE_PASS: ${{ secrets.ANDROID_KEYSTORE_PASSWORD }}
          KEY_ALIAS: ${{ secrets.ANDROID_KEY_ALIAS }}
          KEY_PASS: ${{ secrets.ANDROID_KEY_PASSWORD }}
        run: |
          set -euo pipefail
          if [[ -n "$KEYSTORE_B64" && -n "$KEYSTORE_PASS" && -n "$KEY_ALIAS" && -n "$KEY_PASS" ]]; then
            keystore_path="$RUNNER_TEMP/release.keystore"
            printf '%s' "$KEYSTORE_B64" | base64 -d > "$keystore_path"
            chmod 600 "$keystore_path"
            cat > app/android/key.properties <<EOF
          storeFile=$keystore_path
          storePassword=$KEYSTORE_PASS
          keyAlias=$KEY_ALIAS
          keyPassword=$KEY_PASS
          EOF
            chmod 600 app/android/key.properties
            echo "signed=true" >> "$GITHUB_OUTPUT"
          else
            echo "signed=false" >> "$GITHUB_OUTPUT"
          fi
```

## Automatic Version Management

- Base semantic version is stored in `app/pubspec.yaml`.
- Tag pushes (`vX.Y.Z`) set `versionName` to `X.Y.Z`.
- `versionCode` is automatically computed as `base_build + github.run_number` and synced across `pubspec.yaml`, `Cargo.toml`, `Cargo.lock`, and `app/lib/update_check.dart` via `tool/version.dart`.

## Platform Note

This repository builds **Android APKs only**. No `.aab`, Windows, macOS, Linux, or iOS builds are produced by CI.
