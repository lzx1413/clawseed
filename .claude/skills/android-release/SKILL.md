---
name: android-release
description: Execute the ClawSeed Android release flow end-to-end: bump the app version, write bilingual CHANGELOG release notes (Chinese first, English after), verify locally, commit and push an annotated vX.Y.Z tag that triggers GitHub Actions to build/sign the arm64 APK, upload it to Aliyun OSS (dl.clawseed.top), publish the GitHub Release from the same CHANGELOG section, and update update.json for in-app update checks. Use whenever the user asks to cut/prepare/publish an Android release, 发版, 发布新版本, 打包发布, 更新发布说明/update.json, or troubleshoot a failed Android APK workflow run.
---

# ClawSeed Android Release

Cloud CI owns signing, OSS upload, and GitHub Release publication. A release is driven by a version bump plus an annotated tag; never upload manually or edit GitHub release notes out of band.

## Single source of truth: CHANGELOG.md

`tools/build-oss-update.mjs` extracts the `## <version> — YYYY-MM-DD` section from `CHANGELOG.md` and uses the exact same text for:

- `update.json.releaseNotes` (shown in the app's 更新日志), and
- `build/release-notes.md`, which the workflow passes as the GitHub Release body (`body_path`).

Because of that, editing `CHANGELOG.md` is the only step needed to keep the GitHub Release page and the in-app update log aligned. Never paste different notes on GitHub or in OSS.

Write each new section **Chinese first, English after**:

```markdown
## X.Y.Z — YYYY-MM-DD

### 中文

#### Android 更新
- ...

#### Agent
- ...

#### 验证
- ...

### English

#### Android updates
- ...

#### Agent
- ...

#### Verification
- ...
```

Keep the section ending before the next `## ` heading; extraction stops at the next level-1/2 heading. Do not put another `## ` inside the notes.

## Version rules

- Bump `versionCode` (+1) and `versionName` (`X.Y.Z`) in `clients/android/app/build.gradle.kts`. `versionCode` is a plain monotonic APK integer.
- The tag must be `vX.Y.Z` and exactly match `versionName`, or the workflow fails "Verify tag, Gradle and APK versions match".
- `update.json.versionCode` is derived by the script as `major*10000+minor*100+patch`; `AppUpdateChecker` compares parsed `versionName` (same formula) and requires the remote version to be strictly higher than the installed one, so always bump patch at minimum.
- Workspace crates and `SDK_VERSION` stay at `0.8.0` unless the task explicitly changes them.
- Update the News bullet in `README.md` and `README_zh.md` to match the new release summary.

## Pre-flight verification

Run before committing the release prep:

```bash
./tools/ci-local.sh                       # fmt, clippy -D warnings, checks, release build, nextest
cd clients/android
./gradlew :sdk:core:test :sdk:android:testDebugUnitTest :app:testDebugUnitTest
```

If the Gradle wrapper has trouble resolving instrumented/local test tasks, use the cached Gradle binary (`~/.gradle/wrapper/dists/gradle-9.5.1-bin/*/gradle-9.5.1/bin/gradle`). A local `assembleRelease` also works for smoke checks: `release` signing is read from `clients/android/local.properties` (points at `keystores/clawseed-release.jks`); never commit that file or the keystore.

Validate manifest/notes generation with a dummy or freshly built APK named `clawseed-X.Y.Z-arm64-v8a.apk`:

```bash
node tools/build-oss-update.mjs --version X.Y.Z --apk /tmp/clawseed-X.Y.Z-arm64-v8a.apk \
  --out /tmp/update.json --notes-out /tmp/release-notes.md
```

The script fails fast if `CHANGELOG.md` has no matching section, the APK is missing/empty, or the filename is wrong. Also check workflow YAML parses.

## Release steps

1. Bump `versionCode`/`versionName`, add the bilingual `CHANGELOG.md` section, refresh README news.
2. Run the pre-flight verification above.
3. Commit directly on `main` (do not create a branch unless asked):

   ```bash
   git add CHANGELOG.md README.md README_zh.md clients/android/app/build.gradle.kts
   git commit -m "chore(release): prepare vX.Y.Z"
   git push origin main
   ```

   Include in the commit body: version bump (`versionCode`/`versionName`), change summary, verification commands/results, and the prompt/cache cost note required by `CLAUDE.md` (docs/release metadata only ⇒ zero model-visible tokens and no prompt-cache impact).

4. Create and push an annotated tag pointing at the release commit:

   ```bash
   git tag -a vX.Y.Z -m "ClawSeed Android X.Y.Z" \
     -m "See CHANGELOG.md for release notes and verification."
   git push origin vX.Y.Z
   ```

5. Watch the tag-triggered `.github/workflows/android-apk.yml` run (~13 minutes):

   ```bash
   gh run list --workflow=android-apk.yml --limit 3
   gh run watch <run-id> --exit-status --interval 30
   ```

   Pipeline order: native gateway build → bundled runtime (downloads pinned Ubuntu snapshot debs; transient 502/503/500 from `snapshot.ubuntu.com` are retried with backoff, so wait for the run rather than assuming failure) → runtime extraction test → `assembleRelease` → signature + tag/Gradle/APK version checks → `update.json` + `release-notes.md` from `CHANGELOG.md` → ossutil config → APK upload to OSS → public URL HTTP 200/size/SHA-256/Range 206 verification → GitHub Release (body from `build/release-notes.md`) → `update.json` upload to OSS → OSS vs GitHub manifest equality check.

   `workflow_dispatch` only builds and uploads an artifact; it never publishes to OSS or creates a release. Only a `v*` tag push does.

6. Verify the published result:

   ```bash
   curl -sS https://dl.clawseed.top/clawseed/update.json
   curl -sSI https://dl.clawseed.top/clawseed/apks/X.Y.Z/clawseed-X.Y.Z-arm64-v8a.apk
   gh release view vX.Y.Z --json url,body,assets
   ```

   Confirm: `downloadUrl` is `https://dl.clawseed.top/...`, `fallbackDownloadUrl` is the GitHub release asset, `downloadSize` matches the uploaded APK, `releaseNotes` equals the CHANGELOG section (Chinese then English), and the GitHub Release body is identical. OSS responses show `Server: AliyunOSS` and the APK carries `Content-Type: application/vnd.android.package-archive` and `Cache-Control: public, max-age=31536000, immutable`.

## Optional: physical-device update test

To exercise the in-app update path against a published release, overwrite-install a build of current code with an older version name:

1. Temporarily set `versionCode`/`versionName` in `build.gradle.kts` to the previously published version (for example 2.5.2 / 34 when the phone already runs 2.5.2; `adb install -r` works when package + signature match).
2. Rebuild native libs (`./tools/build-clawseed-android.sh aarch64 build`), reuse `build/proot-runtime-arm64/packaged` runtime assets, and build `:app:assembleRelease` (Gradle 9.5.1 is reliable here). Verify `apksigner verify --print-certs` and `aapt2 dump badging`.
3. `adb -s <phone-serial> install -r <apk>`; revert `build.gradle.kts` immediately afterwards so the repo stays clean.
4. In the app, open About → 检查更新: it should show the published version, download from `https://dl.clawseed.top/...` (fallback only on OSS failure), keep downloading when backgrounded, verify the APK, and install.

## Failure handling

- **OSS upload step fails**: the workflow pins ossutil v1.7.19. It has no `--content-type` / `--cache-control` flags; use `--meta "Content-Type:...#Cache-Control:..."`. Fix on `main` first.
- **Tag workflow failed before publishing the release**: the re-run uses the workflow file from the tagged commit, so a fix committed after the tag is not picked up. If that version was never published, delete the local/remote tag, re-point `vX.Y.Z` at the fixed commit with the same annotated tag message, and push it. If code changed meaningfully or the version already shipped, bump to the next patch version instead.
- **`snapshot.ubuntu.com` 5xx during runtime build**: transient; the script retries each deb with exponential backoff. Re-run the job if retries are exhausted.
- **Release notes mismatch**: edit `CHANGELOG.md` (not GitHub), then either re-tag/rebuild or re-extract with `tools/build-oss-update.mjs` to confirm what would be published.
