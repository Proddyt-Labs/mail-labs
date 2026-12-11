// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

fn problems(text: &str) -> Vec<String> {
    check("w.yml", text)
}

fn job(steps: &str) -> String {
    format!(
        "name: W\non: push\npermissions:\n  contents: read\njobs:\n  sign:\n    runs-on: ubuntu-24.04\n    steps:\n{steps}\n  other:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: cargo build --locked\n"
    )
}

#[test]
fn the_repositorys_workflows_pass() {
    let root = crate::root();
    if let Err(e) = run(&root) {
        panic!("{e}");
    }
}

/// The publish job as it was: xtask compiled in the job that then signs with the release key.
#[test]
fn a_signing_job_that_compiles_its_tool_fails() {
    let text = job(
        "      - run: cargo build --locked --release --package xtask\n      - name: Sign the checksums\n        env:\n          MAILCRAFT_RELEASE_KEY: ${{ secrets.MAILCRAFT_RELEASE_KEY }}\n          MAILCRAFT_XTASK: ${{ github.workspace }}/target/release/xtask\n        run: packaging/sign-sums.sh artifacts",
    );
    let p = problems(&text);
    assert!(p.iter().any(|p| p.contains("job `sign`") && p.contains("runs `cargo`") && p.contains("MAILCRAFT_RELEASE_KEY")), "{p:#?}");
    assert!(p.iter().any(|p| p.contains("target/")), "{p:#?}");
    // The job without a key may compile.
    assert!(!p.iter().any(|p| p.contains("job `other`")), "{p:#?}");
}

/// The Windows and macOS jobs as they were: built, then signed, in one job of the environment.
#[test]
fn build_then_sign_in_one_job_fails() {
    let windows = job(
        "      - uses: dtolnay/rust-toolchain@683b588c487a69d01f6c6ddf40f036ff682cc2c8 # master\n      - name: Build (no signing secrets here)\n        run: ./packaging/windows/package.ps1 -Arch x64 -BuildOnly\n      - uses: azure/login@a641126d1b8aa4d1fa005f4f92df94a3a4c4c906 # v3.1.0\n      - run: ./packaging/windows/package.ps1 -Arch x64 -SkipBuild",
    );
    let p = problems(&windows);
    assert!(p.iter().any(|p| p.contains("signs in to Azure") && p.contains("dtolnay/rust-toolchain")), "{p:#?}");
    assert!(p.iter().any(|p| p.contains("without -SkipBuild -NoRun")), "{p:#?}");

    let macos = job(
        "      - run: bash packaging/macos/package.sh --arch universal --build-only\n      - run: bash packaging/macos/import-cert.sh\n      - run: bash packaging/macos/package.sh --arch universal --skip-build\n      - run: |\n          \"$app/Contents/MacOS/MailCraft\" --version",
    );
    let p = problems(&macos);
    assert!(p.iter().filter(|p| p.contains("without --skip-build --no-run")).count() == 2, "{p:#?}");
    assert!(p.iter().any(|p| p.contains("MacOS/MailCraft")), "{p:#?}");
}

#[test]
fn the_release_environment_makes_a_job_keyed_in_either_form() {
    let inline = "jobs:\n  a:\n    environment: ${{ inputs.sign && 'release' || '' }}\n    steps:\n      - run: rustup show\n";
    assert!(problems(inline).iter().any(|p| p.contains("`release` environment") && p.contains("rustup")));
    let block = "jobs:\n  a:\n    environment:\n      name: release\n      url: https://example.org\n    steps:\n      - run: rustc --version\n";
    assert!(problems(block).iter().any(|p| p.contains("`release` environment") && p.contains("rustc")));
    let other = "jobs:\n  a:\n    environment: github-pages\n    steps:\n      - run: cargo build\n";
    assert!(problems(other).is_empty());
}

#[test]
fn what_makes_a_job_keyed() {
    for keyed in [
        "      - run: echo \"$X\"\n        env:\n          X: ${{ secrets.APPLE_CERTIFICATE }}",
        "      - run: echo ${{ secrets['AZURE_CLIENT_ID'] }}",
        "      - run: security import cert.p12 -k build.keychain",
        "      - uses: apple-actions/import-codesign-certs@0000000000000000000000000000000000000000",
    ] {
        let text = job(&format!("{keyed}\n      - run: cargo build"));
        assert!(problems(&text).iter().any(|p| p.contains("job `sign`")), "{keyed}");
    }
    // The token every job has, and the Google desktop client, are not signing material.
    for not_keyed in [
        "${{ secrets.GITHUB_TOKEN }}",
        "${{ secrets.MAILCRAFT_GOOGLE_CLIENT_ID }}",
        "${{ secrets.MAILCRAFT_GOOGLE_CLIENT_SECRET }}",
        "${{ mysecrets.X }}",
    ] {
        let text = job(&format!("      - run: echo {not_keyed}\n      - run: cargo build"));
        assert!(problems(&text).is_empty(), "{not_keyed}: {:#?}", problems(&text));
    }
    // A secret in the workflow's own env reaches every job.
    let top = "env:\n  K: ${{ secrets.MAILCRAFT_RELEASE_KEY }}\njobs:\n  a:\n    steps:\n      - run: cargo test\n";
    assert!(problems(top).iter().any(|p| p.contains("job `a`")));
    // Through a reusable workflow: the caller inherits every secret.
    let inherit = "jobs:\n  a:\n    uses: ./.github/workflows/x.yml\n    secrets: inherit\n  b:\n    steps:\n      - run: cargo test\n";
    assert!(problems(inherit).is_empty(), "a caller runs no step of its own");
}

#[test]
fn comments_and_longer_names_are_not_commands() {
    let text = job(
        "      # cargo, rustup and target/release/xtask never run here\n      - name: Sign  # not cargo\n        env:\n          K: ${{ secrets.MAILCRAFT_RELEASE_KEY }}\n          CARGO_TARGET_DIR: ${{ github.workspace }}/prebuilt\n        run: |\n          . ~/.cargo-free/env\n          cargo-deny-like-tool\n          ./packaging/windows/package.ps1 -Arch x64 -SkipBuild -NoRun\n          bash packaging/macos/package.sh --arch universal --skip-build --no-run",
    );
    assert!(problems(&text).is_empty(), "{:#?}", problems(&text));
}

#[test]
fn every_job_is_read_up_to_the_next() {
    let text = "jobs:\n  a:\n    environment: release\n    steps:\n      - run: echo signed\n  b:\n    steps:\n      - run: cargo build\n  c:\n    environment: release\n    steps:\n      - run: |\n          make\n          cargo build\n";
    let p = problems(text);
    assert_eq!(p.len(), 1, "{p:#?}");
    assert!(p.first().is_some_and(|p| p.starts_with("w.yml:14: job `c`")), "{p:#?}");
}

#[test]
fn read_all_and_write_all_fail() {
    assert!(problems("permissions: read-all\njobs: {}\n").iter().any(|p| p.contains("w.yml:1:") && p.contains("read-all")));
    assert!(problems("jobs:\n  a:\n    permissions: 'write-all'\n").iter().any(|p| p.contains("write-all")));
    assert!(problems("permissions: {}\njobs:\n  a:\n    permissions:\n      contents: read\n").is_empty());
}

#[test]
fn curl_must_be_https_only() {
    let bad = [
        "      - run: curl -fsSL -o x https://example.org/x",
        "      - run: |\n          curl -fsSL -o \"$RUNNER_TEMP/x.deb\" \\\n            \"https://example.org/x.deb\"",
        "      - run: sudo curl --proto =http https://example.org",
        "      - run: x=$(curl -s https://example.org)",
        "      - run: echo a && /usr/bin/curl https://example.org",
    ];
    for b in bad {
        assert!(problems(&job(b)).iter().any(|p| p.contains("curl without")), "{b}");
    }
    let good = [
        "      - run: curl --proto =https --proto-redir =https -fsSL -o x https://example.org/x",
        "      - run: curl --proto '=https' --tlsv1.2 -fsSL -o /tmp/x https://example.org/x",
        "      - run: |\n          curl -fsSL \\\n            --proto \"=https\" -o x https://example.org/x",
        "      - run: sudo apt-get install -y curl git",
        "      - run: pkg install -y bash git curl pkgconf",
        "      # curl https://example.org",
    ];
    for g in good {
        let p: Vec<String> = problems(&job(g)).into_iter().filter(|p| p.contains("curl")).collect();
        assert!(p.is_empty(), "{g}: {p:#?}");
    }
}

/// `packaging/ci/handoff.sh` with these arguments, in `dir`: whether it passed, and what it said.
#[cfg(unix)]
fn handoff(dir: &Path, args: &[&str]) -> (bool, String) {
    let script = crate::root().join("packaging/ci/handoff.sh");
    let out = std::process::Command::new("bash").arg(script).args(args).current_dir(dir).env("RUNNER_TEMP", dir).output().unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[cfg(unix)]
#[test]
fn handoff_checks_digests_and_refuses_names_outside_the_folder() {
    let base = std::env::temp_dir().join(format!("mailcraft-handoff-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let made = base.join("made");
    std::fs::create_dir_all(made.join("x86_64/release")).unwrap();
    std::fs::write(made.join("x86_64/release/mailcraft.exe"), "one").unwrap();
    std::fs::write(made.join("mailcraft-1.dmg"), "two").unwrap();
    let (ok, digest) = handoff(&base, &["seal", "made", "build-a"]);
    assert!(ok, "{digest}");
    let digest = digest.trim().to_string();
    assert_eq!(digest.len(), 64);
    let copy = |name: &str| {
        let to = base.join(name);
        std::fs::create_dir_all(to.join("x86_64/release")).unwrap();
        for f in ["x86_64/release/mailcraft.exe", "mailcraft-1.dmg", "build-a.sha256"] {
            std::fs::copy(made.join(f), to.join(f)).unwrap();
        }
        to
    };
    let pair = format!("build-a={digest}");

    let good = copy("good");
    let (ok, said) = handoff(&base, &["check", "good", &pair, "freebsd?="]);
    assert!(ok, "{said}");
    assert!(!good.join("build-a.sha256").exists());

    let extra = copy("extra");
    std::fs::write(extra.join("added"), "x").unwrap();
    assert!(!handoff(&base, &["check", "extra", &pair]).0);

    let changed = copy("changed");
    std::fs::write(changed.join("mailcraft-1.dmg"), "evil").unwrap();
    assert!(!handoff(&base, &["check", "changed", &pair]).0);

    copy("empty");
    assert!(!handoff(&base, &["check", "empty", "build-a="]).0);

    // A list whose digest is given but whose names leave the folder, or don't start with ./.
    for (case, line) in [("up", "./x/../../outside"), ("bare", "mailcraft-1.dmg"), ("abs", "/etc/passwd"), ("tail", "./x/..")] {
        let dir = base.join(case);
        std::fs::create_dir_all(&dir).unwrap();
        let list = format!("{}  {line}\n", "0".repeat(64));
        std::fs::write(dir.join("evil.sha256"), &list).unwrap();
        // The digest of the list itself, as the job that made it would give it.
        let sum = sha256_hex(list.as_bytes());
        let (ok, said) = handoff(&base, &["check", case, &format!("evil={sum}")]);
        assert!(!ok && (said.contains("isn't under ./") || said.contains("leaves the folder")), "{case}: {said}");
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// SHA-256 in hex, by the system's tool (as handoff.sh computes it).
#[cfg(unix)]
fn sha256_hex(bytes: &[u8]) -> String {
    use std::io::Write as _;
    let tool =
        if std::process::Command::new("sha256sum").arg("--version").output().is_ok() { vec!["sha256sum"] } else { vec!["shasum", "-a", "256"] };
    let mut child = std::process::Command::new(tool[0])
        .args(&tool[1..])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap().to_string()
}

/// A job with a key in it, with `steps` after the key.
fn keyed_job(steps: &str) -> String {
    job(&format!("      - run: echo signing\n        env:\n          K: ${{{{ secrets.MAILCRAFT_RELEASE_KEY }}}}\n{steps}"))
}

fn flagged(steps: &str) -> bool {
    problems(&keyed_job(steps)).iter().any(|p| p.contains("job `sign`"))
}

#[test]
fn a_keyed_job_uses_no_local_action_and_no_cache() {
    assert!(!flagged("      - run: echo nothing built"));
    assert!(flagged("      - uses: ./.github/actions/build"));
    assert!(flagged("      - uses: ./tools/action"));
    assert!(flagged("      - uses: ./.github/workflows/build.yml.sh"));
    assert!(flagged("      - uses: actions/cache@0000000000000000000000000000000000000000"));
    assert!(flagged("      - uses: actions/cache/restore@0000000000000000000000000000000000000000"));
    assert!(flagged("      - uses: Swatinem/rust-cache@0000000000000000000000000000000000000000"));
    // A reusable workflow of this repository is checked itself (release.yml calls package.yml).
    assert!(!flagged("      - uses: ./.github/workflows/package.yml"));
}

#[test]
fn every_secret_at_once_is_keyed() {
    for all in ["${{ toJSON(secrets) }}", "${{ toJson( secrets ) }}", "${{ fromJSON(toJSON(secrets)).X }}"] {
        let text = job(&format!("      - run: echo \"$A\"\n        env:\n          A: {all}\n      - run: cargo build"));
        assert!(problems(&text).iter().any(|p| p.contains("job `sign`") && p.contains("all of them")), "{all}");
    }
}

#[test]
fn a_build_tool_by_path_or_with_exe_counts() {
    for cmd in [
        "/usr/bin/cargo build",
        "~/.cargo/bin/cargo build",
        "C:\\Users\\r\\.cargo\\bin\\cargo.exe build",
        "cargo.exe build",
        "rustup.exe show",
        "$HOME/bin/rustc -V",
    ] {
        assert!(flagged(&format!("      - run: {cmd}")), "{cmd}");
    }
    // Still not part of a longer name.
    assert!(!flagged("      - run: echo cargo-deny-like cargo_x"));
}

#[test]
fn trunk_cross_and_built_programs_count() {
    assert!(flagged("      - run: trunk build --release"));
    assert!(flagged("      - run: cross build --target aarch64-unknown-linux-gnu"));
    assert!(flagged("      - run: ./dist/x86_64-pc-windows-msvc/release/mailcraft --version"));
    assert!(!flagged("      - run: echo crossing trunks"));
}

#[test]
fn scripts_run_from_inside_packaging_must_be_signing_scripts() {
    assert!(flagged("      - working-directory: packaging/linux\n        run: ./package-everything.sh"));
    assert!(flagged("      - run: |\n          ./build.sh\n        working-directory: packaging"));
    assert!(flagged("      - run: ./package.sh --arch universal\n        working-directory: packaging/macos"));
    assert!(!flagged("      - working-directory: packaging\n        run: ./sign-sums.sh ../artifacts"));
    assert!(!flagged("      - working-directory: packaging/macos\n        run: ./package.sh --arch universal --skip-build --no-run"));
    assert!(!flagged("      - working-directory: packaging/windows\n        shell: pwsh\n        run: ./package.ps1 -Arch x64 -SkipBuild -NoRun"));
    // Outside packaging/, `./` is somebody else's business (the other rules still apply).
    assert!(!flagged("      - working-directory: artifacts\n        run: ./list.sh"));
    // The next step doesn't inherit the folder.
    assert!(!flagged("      - working-directory: packaging\n        run: ./sign-sums.sh x\n      - run: ./list.sh"));
}

/// The Play job: the uploader handed on by digest may run where the Play key is the only secret,
/// and nothing else built may; with any other secret beside it, not even the uploader.
#[test]
fn only_the_handed_on_uploader_runs_beside_the_play_key_alone() {
    let play = "jobs:\n  play:\n    environment: release\n    steps:\n      - run: chmod +x uploader/xtask\n      - env:\n          PLAY_SERVICE_ACCOUNT_JSON: ${{ secrets.PLAY_SERVICE_ACCOUNT_JSON }}\n        run: uploader/xtask play-upload aab/a.aab\n";
    assert_eq!(problems(play), Vec::<String>::new());
    let built = play.replace("chmod +x uploader/xtask", "cargo run --package xtask -- play-upload aab/a.aab");
    assert!(problems(&built).iter().any(|p| p.contains("runs `cargo`")), "{:#?}", problems(&built));
    let other = play.replace("uploader/xtask play-upload", "target/release/mailcraft-cli --version; uploader/xtask play-upload");
    assert!(problems(&other).iter().any(|p| p.contains("target/")), "{:#?}", problems(&other));
    let keyed = play.replace("      - run: chmod", "      - env:\n          K: ${{ secrets.ANDROID_UPLOAD_KEYSTORE_BASE64 }}\n        run: chmod");
    assert!(problems(&keyed).iter().any(|p| p.contains("`xtask`")), "{:#?}", problems(&keyed));
}

/// The uploader's exception matches whole words: another path that ends in `uploader/xtask`, or a
/// subcommand that starts with `play-upload`, is not the uploader and stays refused.
#[test]
fn the_uploader_exception_matches_whole_words_only() {
    let play = "jobs:\n  play:\n    environment: release\n    steps:\n      - run: chmod +x uploader/xtask\n      - env:\n          PLAY_SERVICE_ACCOUNT_JSON: ${{ secrets.PLAY_SERVICE_ACCOUNT_JSON }}\n        run: uploader/xtask play-upload aab/a.aab\n";
    let dotted = play.replace("uploader/xtask", "./uploader/xtask");
    assert_eq!(problems(&dotted), Vec::<String>::new());
    let real = "jobs:\n  play:\n    environment: release\n    steps:\n      - env:\n          PLAY_SERVICE_ACCOUNT_JSON: ${{ secrets.PLAY_SERVICE_ACCOUNT_JSON }}\n        run: |\n          uploader/xtask play-upload \"${files[0]}\" || {\n            exit 1\n          }\n";
    assert_eq!(problems(real), Vec::<String>::new());
    for bypass in [
        "/tmp/uploader/xtask play-upload aab/a.aab",
        "uploader/xtask play-upload-other aab/a.aab",
        "x/uploader/xtask play-upload aab/a.aab",
        "uploader/xtask2 play-upload aab/a.aab",
        "uploader/xtask other aab/a.aab",
        "uploader/xtask",
    ] {
        let text = play.replace("uploader/xtask play-upload aab/a.aab", bypass);
        assert!(problems(&text).iter().any(|p| p.contains("`xtask`")), "{bypass}: {:#?}", problems(&text));
    }
    for bypass in ["chmod +x /tmp/uploader/xtask", "chmod +x uploader/xtask-other"] {
        let text = play.replace("chmod +x uploader/xtask", bypass);
        assert!(problems(&text).iter().any(|p| p.contains("`xtask`")), "{bypass}: {:#?}", problems(&text));
    }
}

#[test]
fn without_uploader_runs_takes_out_whole_runs_alone() {
    assert_eq!(without_uploader_runs("uploader/xtask play-upload \"$f\" || {"), "\"$f\" || {");
    assert_eq!(without_uploader_runs("chmod +x ./uploader/xtask"), "");
    assert_eq!(without_uploader_runs("/tmp/uploader/xtask play-upload a"), "/tmp/uploader/xtask play-upload a");
    assert_eq!(without_uploader_runs("uploader/xtask play-upload-other a"), "uploader/xtask play-upload-other a");
    assert_eq!(without_uploader_runs(".//uploader/xtask play-upload"), ".//uploader/xtask play-upload");
}

// The release gates (#2606).

fn gate_problems(text: &str) -> Vec<String> {
    gates("w.yml", text)
}

/// A release workflow as it should be: started by hand, a `version` job that checks the run, and a
/// draft job that waits for it, runs the gate first and deletes the artifacts.
const STARTED: &str = "on:\n  workflow_dispatch:\n    inputs:\n      kind:\n        type: choice\n        options: [dry-run, release]\njobs:\n  version:\n    outputs:\n      release: ${{ steps.v.outputs.release }}\n    steps:\n      - uses: actions/checkout@0000000000000000000000000000000000000000\n      - run: gh api \"repos/r/commits/s/check-runs?check_name=ci-ok\" --jq '.check_runs[] | select(.conclusion == \"success\")' && test \"$from\" = '.github/workflows/ci.yml push'\n      - env:\n          SIGN: ${{ github.event.inputs.kind == 'release' }}\n        run: bash packaging/ci/release-gate.sh\n      - id: v\n        run: echo release=true >>\"$GITHUB_OUTPUT\"\n  package:\n    needs: [version]\n    if: needs.version.outputs.release == 'true'\n    uses: ./.github/workflows/package.yml\n    with:\n      sign: true\n  publish:\n    needs: [version, package]\n    if: \"!cancelled() && needs.version.outputs.release == 'true' && needs.package.result == 'success'\"\n    environment: release\n    permissions:\n      contents: write\n      actions: write\n    steps:\n      - uses: actions/checkout@0000000000000000000000000000000000000000\n      - run: bash packaging/ci/release-gate.sh\n      - env:\n          K: ${{ secrets.MAILCRAFT_RELEASE_KEY }}\n        run: packaging/sign-sums.sh artifacts\n      - run: gh release create v1 --draft --target \"$GITHUB_SHA\"\n      - run: gh api -X DELETE \"repos/r/actions/artifacts/$id\"\n";

#[test]
fn the_release_workflow_as_it_should_be_passes() {
    assert_eq!(gate_problems(STARTED), Vec::<String>::new());
}

#[test]
fn a_tag_never_starts_a_workflow() {
    for on in [
        "on:\n  push:\n    tags:\n      - \"v*\"\n",
        "on:\n  push:\n    tags: [\"v*\"]\n  schedule:\n    - cron: \"1 1 * * *\"\n",
        "on:\n  push:\n    tags-ignore: [\"x\"]\n",
        "on: { push: { tags: [v1] } }\n",
        "on: create\n",
        "on: [push, create]\n",
        "on:\n  create:\n",
        "\"on\":\n  push:\n    tags: [v1]\n",
    ] {
        let text = format!("{on}jobs:\n  a:\n    steps:\n      - run: echo\n");
        assert!(gate_problems(&text).iter().any(|p| p.contains("tag")), "{on}: {:#?}", gate_problems(&text));
    }
    let branches = "on:\n  push:\n    branches: [main]\n  pull_request:\njobs:\n  a:\n    steps:\n      - run: echo\n";
    assert_eq!(gate_problems(branches), Vec::<String>::new());
    // The tag trigger release.yml and freebsd.yml had.
    let old = STARTED.replace("on:\n", "on:\n  push:\n    tags:\n      - \"v[0-9]+.[0-9]+.[0-9]+\"\n");
    let p = gate_problems(&old);
    assert!(p.iter().any(|p| p.contains("a tag starts")), "{p:#?}");
    assert!(p.iter().any(|p| p.contains("`push` starts a workflow that signs")), "{p:#?}");
}

#[test]
fn a_signing_job_runs_the_gate_first_and_always() {
    // Gate, then the rest.
    let ok = "on:\n  workflow_call:\njobs:\n  sign:\n    environment: release\n    steps:\n      - uses: actions/checkout@0000000000000000000000000000000000000000\n      - run: bash packaging/ci/release-gate.sh\n      - run: echo signing\n";
    assert_eq!(gate_problems(ok), Vec::<String>::new());
    // No gate at all: the tag-era guard.
    let none = ok.replace("bash packaging/ci/release-gate.sh", "test \"$GITHUB_REF_TYPE\" = tag");
    assert!(gate_problems(&none).iter().any(|p| p.contains("job `sign`") && p.contains("doesn't run")), "{:#?}", gate_problems(&none));
    // The gate after another step.
    let late = ok.replace("      - run: bash packaging", "      - run: echo first\n      - run: bash packaging");
    assert!(gate_problems(&late).iter().any(|p| p.contains("doesn't run")), "{:#?}", gate_problems(&late));
    // The gate skipped by a condition.
    let skipped = ok.replace("      - run: bash packaging", "      - if: inputs.sign\n        run: bash packaging");
    assert!(gate_problems(&skipped).iter().any(|p| p.contains("has an `if:`")), "{:#?}", gate_problems(&skipped));
    let named = ok.replace("      - run: bash packaging", "      - name: Gate\n        if: inputs.sign\n        run: bash packaging");
    assert!(gate_problems(&named).iter().any(|p| p.contains("has an `if:`")), "{:#?}", gate_problems(&named));
    // A shell `if` after the gate is no step condition, but it is a command beside the gate.
    let shell = ok.replace(
        "      - run: bash packaging/ci/release-gate.sh",
        "      - run: |\n          bash packaging/ci/release-gate.sh\n          if [ -n x ]; then echo; fi",
    );
    // Not a step condition, but a command after the gate: the gate stands alone in its step.
    assert!(gate_problems(&shell).iter().any(|p| p.contains("doesn't run")), "{:#?}", gate_problems(&shell));
    // Told it isn't signing by anything but the job's own input.
    let told = ok.replace("      - run: bash packaging", "      - env:\n          SIGN: false\n        run: bash packaging");
    assert!(gate_problems(&told).iter().any(|p| p.contains("SIGN")), "{:#?}", gate_problems(&told));
    // The job's own input, with the environment named only when it signs (review A, P2-3a).
    let input = told.replace("SIGN: false", "SIGN: ${{ inputs.sign }}");
    assert!(gate_problems(&input).iter().any(|p| p.contains("only when it signs")), "{:#?}", gate_problems(&input));
    let tied = input.replace("    environment: release\n", "    environment: ${{ inputs.sign && 'release' || '' }}\n");
    assert_eq!(gate_problems(&tied), Vec::<String>::new());
    let held = input.replace("    environment: release\n", "    environment: release\n    if: inputs.sign\n");
    assert_eq!(gate_problems(&held), Vec::<String>::new());
    // A secret is as good as the environment; a job without signing material needs no gate.
    let secret = ok.replace("    environment: release\n", "").replace("echo signing", "echo ${{ secrets.APPLE_CERTIFICATE }}");
    assert_eq!(gate_problems(&secret), Vec::<String>::new());
    let bare = secret.replace("      - run: bash packaging/ci/release-gate.sh\n", "");
    assert!(gate_problems(&bare).iter().any(|p| p.contains("job `sign`")), "{:#?}", gate_problems(&bare));
    let unkeyed = "on:\n  workflow_call:\njobs:\n  build:\n    steps:\n      - run: cargo build\n";
    assert_eq!(gate_problems(unkeyed), Vec::<String>::new());
}

#[test]
fn a_started_workflow_signs_only_after_version() {
    // The tag-era conditions.
    let tag = STARTED.replace(
        "    if: needs.version.outputs.release == 'true'\n    uses",
        "    if: github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')\n    uses",
    );
    assert!(gate_problems(&tag).iter().any(|p| p.contains("job `package`") && p.contains("doesn't run only on")), "{:#?}", gate_problems(&tag));
    // Or-ed with something else.
    let or = STARTED
        .replace("    if: needs.version.outputs.release == 'true'\n", "    if: needs.version.outputs.release == 'true' || github.actor == 'x'\n");
    assert!(gate_problems(&or).iter().any(|p| p.contains("job `package`")), "{:#?}", gate_problems(&or));
    // Without waiting for `version`.
    let free = STARTED.replace("    needs: [version, package]\n", "    needs: [package]\n");
    assert!(gate_problems(&free).iter().any(|p| p.contains("job `publish`") && p.contains("doesn't need `version`")), "{:#?}", gate_problems(&free));
    let listed = STARTED.replace("    needs: [version, package]\n", "    needs:\n      - package\n      - version\n");
    assert_eq!(gate_problems(&listed), Vec::<String>::new());
    // A test build's call asks for no signing and needs nothing.
    let dry = STARTED.replace(
        "  package:\n",
        "  dry-run:\n    if: inputs.kind == 'dry-run'\n    uses: ./.github/workflows/package.yml\n    with:\n      sign: false\n  package:\n",
    );
    assert_eq!(gate_problems(&dry), Vec::<String>::new());
    // ...but one that asks to sign is held to the release run.
    let signed_dry = dry.replace("      sign: false\n", "      sign: ${{ inputs.kind == 'dry-run' }}\n");
    assert!(
        gate_problems(&signed_dry).iter().any(|p| p.contains("job `dry-run`") && p.contains("asks a reusable workflow to sign")),
        "{:#?}",
        gate_problems(&signed_dry)
    );
    // Another start than by hand.
    let scheduled = STARTED.replace("on:\n", "on:\n  schedule:\n    - cron: \"1 1 * * *\"\n");
    assert!(gate_problems(&scheduled).iter().any(|p| p.contains("`schedule` starts")), "{:#?}", gate_problems(&scheduled));
}

#[test]
fn the_version_job_checks_before_it_says_release() {
    let no_gate = STARTED.replace("        run: bash packaging/ci/release-gate.sh\n      - id: v", "        run: echo trust me\n      - id: v");
    assert!(gate_problems(&no_gate).iter().any(|p| p.contains("job `version` doesn't run")), "{:#?}", gate_problems(&no_gate));
    let no_ci = STARTED.replace("check_name=ci-ok", "check_name=other");
    assert!(gate_problems(&no_ci).iter().any(|p| p.contains("`ci-ok`")), "{:#?}", gate_problems(&no_ci));
    let carries_on = STARTED.replace("  version:\n", "  version:\n    continue-on-error: true\n");
    assert!(gate_problems(&carries_on).iter().any(|p| p.contains("continue-on-error")), "{:#?}", gate_problems(&carries_on));
    let early = STARTED
        .replace(
            "      - run: gh api \"repos/r/commits",
            "      - run: echo release=true >>\"$GITHUB_OUTPUT\"\n      - run: gh api \"repos/r/commits",
        )
        .replace("        run: echo release=true >>\"$GITHUB_OUTPUT\"\n", "        run: echo done\n");
    assert!(gate_problems(&early).iter().any(|p| p.contains("last step")), "{:#?}", gate_problems(&early));
    let missing = STARTED.replace("  version:\n", "  check:\n");
    assert!(gate_problems(&missing).iter().any(|p| p.contains("no `version` job")), "{:#?}", gate_problems(&missing));
}

#[test]
fn the_draft_job_alone_deletes_the_artifacts() {
    let kept = STARTED.replace("      - run: gh api -X DELETE \"repos/r/actions/artifacts/$id\"\n", "");
    assert!(gate_problems(&kept).iter().any(|p| p.contains("doesn't delete")), "{:#?}", gate_problems(&kept));
    let before = STARTED
        .replace("      - run: gh api -X DELETE \"repos/r/actions/artifacts/$id\"\n", "")
        .replace("      - run: gh release create", "      - run: gh api -X DELETE \"repos/r/actions/artifacts/$id\"\n      - run: gh release create");
    assert!(gate_problems(&before).iter().any(|p| p.contains("doesn't delete")), "{:#?}", gate_problems(&before));
    let no_permission = STARTED.replace("      actions: write\n", "");
    assert!(gate_problems(&no_permission).iter().any(|p| p.contains("without `actions: write`")), "{:#?}", gate_problems(&no_permission));
    let elsewhere = STARTED.replace("  version:\n", "  version:\n    permissions:\n      actions: write\n");
    assert!(gate_problems(&elsewhere).iter().any(|p| p.contains("job `version` has `actions: write`")), "{:#?}", gate_problems(&elsewhere));
    let everywhere = STARTED.replace("jobs:\n", "permissions:\n  actions: write\njobs:\n");
    assert!(gate_problems(&everywhere).iter().any(|p| p.contains("whole workflow")), "{:#?}", gate_problems(&everywhere));
}

#[test]
fn artifacts_on_the_way_to_a_release_are_short_lived() {
    let upload = |extra: &str| {
        format!(
            "jobs:\n  a:\n    steps:\n      - uses: actions/upload-artifact@0000000000000000000000000000000000000000\n        with:\n          name: x\n{extra}"
        )
    };
    assert!(retention("w.yml", &upload("")).iter().any(|p| p.contains("90 days")));
    assert!(retention("w.yml", &upload("          retention-days: 30\n")).iter().any(|p| p.contains("`30` days")));
    assert_eq!(retention("w.yml", &upload("          retention-days: 1\n")), Vec::<String>::new());
    assert_eq!(retention("w.yml", &upload(&format!("          retention-days: {RETENTION}\n"))), Vec::<String>::new());
    // The path: release.yml, what it calls, and what that calls; not the rest.
    let texts: Vec<(String, String)> = [
        ("release.yml", STARTED.replace("package.yml", "package.yml\n  e2e:\n    uses: ./.github/workflows/e2e.yml")),
        ("package.yml", "on:\n  workflow_call:\njobs:\n  a:\n    uses: ./.github/workflows/inner.yml\n".to_string()),
        ("inner.yml", "on:\n  workflow_call:\njobs: {}\n".to_string()),
        ("e2e.yml", "on:\n  workflow_call:\njobs: {}\n".to_string()),
        ("ci.yml", "on:\n  push:\njobs:\n  a:\n    steps:\n      - run: cargo test\n".to_string()),
    ]
    .into_iter()
    .map(|(n, t)| (n.to_string(), t))
    .collect();
    let mut path = release_path(&texts);
    path.sort();
    assert_eq!(path, ["e2e.yml", "inner.yml", "package.yml", "release.yml"]);
}

/// `packaging/ci/release-gate.sh` with these variables (and nothing else of the runner's):
/// whether it let the job go on, and what it said.
#[cfg(unix)]
fn release_gate(vars: &[(&str, &str)]) -> (bool, String) {
    let script = crate::root().join("packaging/ci/release-gate.sh");
    let out = std::process::Command::new("bash")
        .arg(script)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .envs(vars.iter().copied())
        .output()
        .unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[cfg(unix)]
#[test]
fn the_release_gate_lets_only_a_release_run_by_hand_on_main_by_the_allow_list_through() {
    let run = [
        ("GITHUB_EVENT_NAME", "workflow_dispatch"),
        ("GITHUB_REF", "refs/heads/main"),
        ("KIND", "release"),
        ("GITHUB_ACTOR", "benandez"),
        ("GITHUB_TRIGGERING_ACTOR", "benandez"),
    ];
    let with_all = |set: &[(&str, &str)]| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> =
            run.iter().filter(|(k, _)| !set.iter().any(|(s, _)| s == k)).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        v.extend(set.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        v
    };
    let with = |key: &str, value: &str| with_all(&[(key, value)]);
    let gate = |vars: &[(String, String)]| {
        let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        release_gate(&refs)
    };
    let (ok, said) = release_gate(&run);
    assert!(ok, "{said}");
    // GitHub's own spelling of the logins (review A and B, P2-1): compared without regard to case.
    for who in ["james-chapman", "jeremy8776", "James-Chapman", "Jeremy8776", "BenAndez"] {
        let (ok, said) = gate(&with_all(&[("GITHUB_ACTOR", who), ("GITHUB_TRIGGERING_ACTOR", who)]));
        assert!(ok, "{who}: {said}");
    }
    for (key, value) in [
        ("GITHUB_EVENT_NAME", "push"),
        ("GITHUB_EVENT_NAME", "schedule"),
        ("GITHUB_REF", "refs/tags/v1.0.0"),
        ("GITHUB_REF", "refs/heads/feature"),
        ("GITHUB_REF", "refs/heads/main-x"),
        ("GITHUB_REF", "refs/pull/1/merge"),
        ("KIND", "dry-run"),
        ("KIND", ""),
        ("GITHUB_ACTOR", "someone-else"),
        ("GITHUB_ACTOR", "benandez2"),
        ("GITHUB_ACTOR", "BENANDEZ "),
        ("GITHUB_ACTOR", ""),
        // A re-run by someone else of a run an allowed person started.
        ("GITHUB_TRIGGERING_ACTOR", "someone-else"),
        ("GITHUB_TRIGGERING_ACTOR", ""),
    ] {
        let (ok, said) = gate(&with(key, value));
        assert!(!ok && said.contains("::error::"), "{key}={value}: {said}");
    }
    // Told it isn't signing by anything but `false`: still checked.
    for sign in ["no", "", "False", "true"] {
        let (ok, said) = gate(&with_all(&[("SIGN", sign), ("GITHUB_REF", "refs/heads/feature")]));
        assert!(!ok && said.contains("::error::"), "SIGN={sign}: {said}");
    }
    // Each one missing.
    for (key, _) in run {
        let vars: Vec<(String, String)> = run.iter().filter(|(k, _)| *k != key).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert!(!gate(&vars).0, "without {key}");
    }
    // A job that doesn't sign (an unsigned build) goes on, whoever started it from wherever.
    let (ok, said) = release_gate(&[("SIGN", "false"), ("GITHUB_REF", "refs/heads/feature")]);
    assert!(ok && said.contains("not signing"), "{said}");
}

/// What a line-based reading could be fooled by (CodeRabbit's review of #2606).
#[test]
fn the_gates_read_what_github_reads() {
    // A step that only names the gate doesn't run it.
    let ok = "on:\n  workflow_call:\njobs:\n  sign:\n    environment: release\n    steps:\n      - run: bash packaging/ci/release-gate.sh\n";
    assert_eq!(gate_problems(ok), Vec::<String>::new());
    for named in ["echo packaging/ci/release-gate.sh", "bash packaging/ci/release-gate.sh || true", "cat packaging/ci/release-gate.sh"] {
        let text = ok.replace("bash packaging/ci/release-gate.sh", named);
        assert!(gate_problems(&text).iter().any(|p| p.contains("doesn't run")), "{named}: {:#?}", gate_problems(&text));
    }
    assert_eq!(gate_problems(&ok.replace("bash packaging", "./packaging")), Vec::<String>::new());
    // A gate whose refusal is ignored.
    let ignored = ok.replace("      - run: bash", "      - continue-on-error: true\n        run: bash");
    assert!(gate_problems(&ignored).iter().any(|p| p.contains("continue-on-error")), "{:#?}", gate_problems(&ignored));

    // Inline `on:` maps: the events, not their inputs.
    let inline = STARTED.replace(
        "on:\n  workflow_dispatch:\n    inputs:\n      kind:\n        type: choice\n        options: [dry-run, release]\n",
        "on: { workflow_dispatch: { inputs: { kind: { type: choice, options: [dry-run, release] } } } }\n",
    );
    assert_eq!(gate_problems(&inline), Vec::<String>::new());
    let pushed = inline.replace("on: { workflow_dispatch:", "on: { push: { branches: [main] }, workflow_dispatch:");
    assert!(gate_problems(&pushed).iter().any(|p| p.contains("`push` starts")), "{:#?}", gate_problems(&pushed));

    // A push without branches starts on tags too.
    for on in ["on: push\n", "on: [push, pull_request]\n", "on:\n  push:\n    paths: [src/**]\n", "on:\n  push:\n"] {
        let text = format!("{on}jobs:\n  a:\n    steps:\n      - run: echo\n");
        assert!(gate_problems(&text).iter().any(|p| p.contains("without `branches:`")), "{on}: {:#?}", gate_problems(&text));
    }
    for on in ["on:\n  push:\n    branches-ignore: [x]\n", "on:\n  push: { branches: [main] }\n"] {
        let text = format!("{on}jobs:\n  a:\n    steps:\n      - run: echo\n");
        assert_eq!(gate_problems(&text), Vec::<String>::new(), "{on}");
    }

    // `ci-ok` asked for but its result not read.
    let unread = STARTED.replace(" --jq '.check_runs[] | select(.conclusion == \"success\")'", "");
    assert!(gate_problems(&unread).iter().any(|p| p.contains("`ci-ok` passed")), "{:#?}", gate_problems(&unread));

    // An inline `with:` that asks to sign.
    let dry = "  dry-run:\n    if: github.event.inputs.kind == 'dry-run'\n    uses: ./.github/workflows/package.yml\n    with: { sign: false, freebsd: true }\n  package:\n";
    assert_eq!(gate_problems(&STARTED.replace("  package:\n", dry)), Vec::<String>::new());
    let signing = STARTED.replace("  package:\n", &dry.replace("sign: false", "sign: true"));
    assert!(
        gate_problems(&signing).iter().any(|p| p.contains("job `dry-run`") && p.contains("asks a reusable workflow to sign")),
        "{:#?}",
        gate_problems(&signing)
    );

    // The release output inside a group a `!` turns around.
    let negated = STARTED.replace(
        "    if: needs.version.outputs.release == 'true'\n",
        "    if: \"!(always() && needs.version.outputs.release == 'true' && false)\"\n",
    );
    assert!(
        gate_problems(&negated).iter().any(|p| p.contains("job `package`") && p.contains("doesn't run only on")),
        "{:#?}",
        gate_problems(&negated)
    );

    // `actions: write` in an inline map.
    let inline_write = STARTED.replace("  version:\n", "  version:\n    permissions: { contents: read, actions: write }\n");
    assert!(gate_problems(&inline_write).iter().any(|p| p.contains("job `version` has `actions: write`")), "{:#?}", gate_problems(&inline_write));
    assert!(!writes_actions("permissions: { contents: read, actions: read }"));
    assert!(!writes_actions("gh-actions: write"));

    // Retention set anywhere but the action's input doesn't count.
    let upload = "jobs:\n  a:\n    steps:\n      - uses: actions/upload-artifact@0000000000000000000000000000000000000000\n        env:\n          retention-days: 1\n        with:\n          name: x\n";
    assert!(retention("w.yml", upload).iter().any(|p| p.contains("90 days")), "{:#?}", retention("w.yml", upload));
    let inline_with = "jobs:\n  a:\n    steps:\n      - uses: actions/upload-artifact@0000000000000000000000000000000000000000\n        with: { name: x, retention-days: 1 }\n";
    assert_eq!(retention("w.yml", inline_with), Vec::<String>::new());

    // A quoted call is still a call.
    let texts: Vec<(String, String)> = [
        ("release.yml", STARTED.replace("uses: ./.github/workflows/package.yml", "uses: \"./.github/workflows/package.yml\"")),
        ("package.yml", "on:\n  workflow_call:\njobs: {}\n".to_string()),
    ]
    .into_iter()
    .map(|(n, t)| (n.to_string(), t))
    .collect();
    let mut path = release_path(&texts);
    path.sort();
    assert_eq!(path, ["package.yml", "release.yml"]);
}

/// More of the same, from CodeRabbit's review of the pull request.
#[test]
fn the_gates_read_what_github_runs() {
    // A branch filter in an inline `on:` map keeps tags out; without one it doesn't.
    let inline = "on: { push: { branches: [main] }, pull_request: {} }\njobs:\n  a:\n    steps:\n      - run: echo\n";
    assert_eq!(gate_problems(inline), Vec::<String>::new());
    let paths = inline.replace("branches: [main]", "paths: [src]").replace("pull_request: {}", "pull_request: { branches: [main] }");
    assert!(gate_problems(&paths).iter().any(|p| p.contains("without `branches:`")), "{:#?}", gate_problems(&paths));

    // The gate in a step's name, or its env, isn't run.
    let ok = "on:\n  workflow_call:\njobs:\n  sign:\n    environment: release\n    steps:\n      - run: bash packaging/ci/release-gate.sh\n";
    let in_name = ok.replace(
        "      - run: bash packaging/ci/release-gate.sh\n",
        "      - name: >-\n          bash packaging/ci/release-gate.sh\n        run: echo signing\n",
    );
    assert!(gate_problems(&in_name).iter().any(|p| p.contains("doesn't run")), "{:#?}", gate_problems(&in_name));
    let in_env = ok.replace(
        "      - run: bash packaging/ci/release-gate.sh\n",
        "      - env:\n          X: bash packaging/ci/release-gate.sh\n        run: echo signing\n",
    );
    assert!(gate_problems(&in_env).iter().any(|p| p.contains("doesn't run")), "{:#?}", gate_problems(&in_env));
    let block = ok.replace(
        "      - run: bash packaging/ci/release-gate.sh\n",
        "      - name: Gate\n        run: |\n          bash packaging/ci/release-gate.sh\n",
    );
    assert_eq!(gate_problems(&block), Vec::<String>::new());

    // SIGN set for the whole job, or the whole workflow, reaches the gate too.
    let job_sign = ok.replace("    environment: release\n", "    environment: release\n    env:\n      SIGN: 'false'\n");
    assert!(gate_problems(&job_sign).iter().any(|p| p.contains("SIGN is")), "{:#?}", gate_problems(&job_sign));
    let top_sign = ok.replace("jobs:\n", "env:\n  SIGN: false\njobs:\n");
    assert!(gate_problems(&top_sign).iter().any(|p| p.contains("SIGN is")), "{:#?}", gate_problems(&top_sign));
    let input = ok
        .replace("    environment: release\n", "    environment: ${{ inputs.sign && 'release' || '' }}\n    env:\n      SIGN: ${{ inputs.sign }}\n");
    assert_eq!(gate_problems(&input), Vec::<String>::new());

    // The version job's gate and its `ci-ok` check can't be skipped.
    let gate_if = STARTED.replace(
        "      - env:\n          SIGN: ${{ github.event.inputs.kind == 'release' }}\n",
        "      - if: false\n        env:\n          SIGN: ${{ github.event.inputs.kind == 'release' }}\n",
    );
    assert!(gate_problems(&gate_if).iter().any(|p| p.contains("job `version` runs") && p.contains("`if:`")), "{:#?}", gate_problems(&gate_if));
    let ci_if = STARTED.replace("      - run: gh api \"repos/r/commits", "      - if: false\n        run: gh api \"repos/r/commits");
    assert!(gate_problems(&ci_if).iter().any(|p| p.contains("checks `ci-ok` in a step with an `if:`")), "{:#?}", gate_problems(&ci_if));
}

/// CodeRabbit's second pass over the pull request.
#[test]
fn the_gates_read_yaml_as_github_does() {
    let quick = |on: &str| gate_problems(&format!("{on}jobs:\n  a:\n    steps:\n      - run: echo\n"));
    // A quoted `create` is `create`.
    assert!(quick("on:\n  \"create\":\n").iter().any(|p| p.contains("`create`")), "{:#?}", quick("on:\n  \"create\":\n"));
    // A path with `branches` in it is not a branch filter.
    assert!(quick("on: { push: { paths: [branches/**] } }\n").iter().any(|p| p.contains("without `branches:`")));
    assert!(quick("on:\n  push: { paths: [branches/**] }\n").iter().any(|p| p.contains("without `branches:`")));
    assert_eq!(quick("on:\n  push: { \"branches\": [main] }\n"), Vec::<String>::new());
    // An input called `tags` is not a tag filter; a real one still is.
    assert_eq!(quick("on:\n  workflow_dispatch:\n    inputs:\n      tags:\n        type: string\n"), Vec::<String>::new());
    assert!(quick("on:\n  push:\n    branches: [main]\n    tags: [v1]\n").iter().any(|p| p.contains("a tag starts")));

    // The gate is the step's only command.
    let ok = "on:\n  workflow_call:\njobs:\n  sign:\n    environment: release\n    steps:\n      - uses: actions/checkout@0000000000000000000000000000000000000000\n      - run: bash packaging/ci/release-gate.sh\n";
    let masked = ok.replace(
        "      - run: bash packaging/ci/release-gate.sh\n",
        "      - run: |\n          set +e\n          bash packaging/ci/release-gate.sh\n          echo fine\n",
    );
    assert!(gate_problems(&masked).iter().any(|p| p.contains("doesn't run")), "{:#?}", gate_problems(&masked));
    let alone = ok.replace("      - run: bash packaging/ci/release-gate.sh\n", "      - run: |\n          bash packaging/ci/release-gate.sh\n");
    assert_eq!(gate_problems(&alone), Vec::<String>::new());
    // A step that only names checkout is not a checkout.
    let named = ok.replace("      - run: bash", "      - name: like actions/checkout@x\n        run: echo before\n      - run: bash");
    assert!(gate_problems(&named).iter().any(|p| p.contains("doesn't run")), "{:#?}", gate_problems(&named));

    // `actions: write` with a quoted key.
    assert!(writes_actions("permissions: { \"actions\": write }"));
    assert!(writes_actions("'actions': 'write'"));

    // The clean-up must run on the successful path.
    let skipped = STARTED.replace("      - run: gh api -X DELETE", "      - if: failure()\n        run: gh api -X DELETE");
    assert!(gate_problems(&skipped).iter().any(|p| p.contains("doesn't delete")), "{:#?}", gate_problems(&skipped));

    // `$/` is the same repository's workflow.
    let texts: Vec<(String, String)> = [
        ("release.yml", STARTED.replace("uses: ./.github/workflows/package.yml", "uses: $/.github/workflows/package.yml")),
        ("package.yml", "on:\n  workflow_call:\njobs: {}\n".to_string()),
    ]
    .into_iter()
    .map(|(n, t)| (n.to_string(), t))
    .collect();
    let mut path = release_path(&texts);
    path.sort();
    assert_eq!(path, ["package.yml", "release.yml"]);

    // A quoted one day is one day.
    let upload = "jobs:\n  a:\n    steps:\n      - uses: actions/upload-artifact@0000000000000000000000000000000000000000\n        with:\n          retention-days: '1'\n";
    assert_eq!(retention("w.yml", upload), Vec::<String>::new());
    assert!(!retention("w.yml", &upload.replace("'1'", "'2'")).is_empty());
}

/// CodeRabbit's third pass: what means the same is read the same.
#[test]
fn the_same_meaning_passes_the_same() {
    let ok = "on:\n  workflow_call:\njobs:\n  sign:\n    environment: release\n    steps:\n      - uses: 'actions/checkout@0000000000000000000000000000000000000000'\n      - run: bash packaging/ci/release-gate.sh\n";
    assert_eq!(gate_problems(ok), Vec::<String>::new());
    for cond in ["success()", "${{ success() }}", "\"success()\""] {
        let text = STARTED.replace("      - run: gh api -X DELETE", &format!("      - if: {cond}\n        run: gh api -X DELETE"));
        assert_eq!(gate_problems(&text), Vec::<String>::new(), "{cond}");
    }
    let always = STARTED.replace("      - run: gh api -X DELETE", "      - if: always()\n        run: gh api -X DELETE");
    assert!(gate_problems(&always).iter().any(|p| p.contains("doesn't delete")));
}

/// The two security reviews of #2609: what a plausible unsafe edit could slip past.
#[test]
fn the_gates_hold_against_the_reviews_edits() {
    let ok = "on:\n  workflow_call:\njobs:\n  sign:\n    environment: ${{ inputs.sign && 'release' || '' }}\n    steps:\n      - uses: actions/checkout@0000000000000000000000000000000000000000\n        with:\n          persist-credentials: false\n      - env:\n          SIGN: ${{ inputs.sign }}\n        run: bash packaging/ci/release-gate.sh\n      - env:\n          K: ${{ secrets.MAILCRAFT_RELEASE_KEY }}\n        run: packaging/sign-sums.sh artifacts\n";
    assert_eq!(gate_problems(ok), Vec::<String>::new());
    let has = |text: &str, what: &str| gate_problems(text).iter().any(|p| p.contains(what));

    // SIGN in an inline map, quoted, or in another case, is SIGN.
    for env in [
        "      - env: { SIGN: \"false\" }\n",
        "      - env: { A: '${{ x }}', SIGN: false }\n",
        "      - env:\n          \"SIGN\": false\n",
        "      - env:\n          sign: false\n",
    ] {
        let text = ok.replace("      - env:\n          SIGN: ${{ inputs.sign }}\n", env);
        assert!(has(&text, "SIGN is"), "{env}: {:#?}", gate_problems(&text));
    }
    let inline = ok.replace("      - env:\n          SIGN: ${{ inputs.sign }}\n", "      - env: { SIGN: ${{ inputs.sign }}, B: c }\n");
    assert_eq!(gate_problems(&inline), Vec::<String>::new());

    // A shell that doesn't stop on a refusal: the step's own, or a default.
    let shell = |s: &str| {
        ok.replace(
            "        run: bash packaging/ci/release-gate.sh\n",
            &format!("        shell: {s}\n        run: bash packaging/ci/release-gate.sh\n"),
        )
    };
    assert!(has(&shell("true {0}"), "shell: true"), "{:#?}", gate_problems(&shell("true {0}")));
    assert_eq!(gate_problems(&shell("bash")), Vec::<String>::new());
    assert_eq!(gate_problems(&shell("pwsh")), Vec::<String>::new());
    let job_default = ok.replace("    steps:\n", "    defaults:\n      run:\n        shell: true {0}\n    steps:\n");
    assert!(has(&job_default, "`defaults:`"), "{:#?}", gate_problems(&job_default));
    let top_default = ok.replace("jobs:\n", "defaults:\n  run: { shell: 'python {0}' }\njobs:\n");
    assert!(has(&top_default, "`defaults:`"), "{:#?}", gate_problems(&top_default));
    let bash_default = ok.replace("    steps:\n", "    defaults:\n      run:\n        shell: bash\n    steps:\n");
    assert_eq!(gate_problems(&bash_default), Vec::<String>::new());

    // A checkout from elsewhere before the gate.
    for key in ["repository: someone/else", "ref: other", "path: elsewhere"] {
        let text = ok.replace("          persist-credentials: false\n", &format!("          persist-credentials: false\n          {key}\n"));
        assert!(has(&text, "checkout before the gate"), "{key}: {:#?}", gate_problems(&text));
    }

    // A step that runs after the gate refused, with a secret or a signing script.
    for cond in ["always()", "failure()", "${{ !cancelled() }}", "always() && inputs.sign"] {
        let text = ok.replace("      - env:\n          K:", &format!("      - if: {cond}\n        env:\n          K:"));
        assert!(has(&text, "runs after the gate refused"), "{cond}: {:#?}", gate_problems(&text));
    }
    let script = ok.replace("      - env:\n          K: ${{ secrets.MAILCRAFT_RELEASE_KEY }}\n", "      - if: always()\n");
    assert!(has(&script, "runs after the gate refused"), "{:#?}", gate_problems(&script));
    // Clean-up that holds nothing may run always.
    let clean = format!("{ok}      - if: always()\n        run: rm -f -- \"$RUNNER_TEMP/upload.keystore\"\n");
    assert_eq!(gate_problems(&clean), Vec::<String>::new());
    // ...unless the job puts a secret in every step's environment.
    let wide = clean.replace("    steps:\n", "    env:\n      K: ${{ secrets.MAILCRAFT_RELEASE_KEY }}\n    steps:\n");
    assert!(has(&wide, "runs after the gate refused"), "{:#?}", gate_problems(&wide));

    // An environment named by any other expression holds signing material and is refused.
    let vars = ok.replace("${{ inputs.sign && 'release' || '' }}", "${{ vars.X }}");
    assert!(has(&vars, "by the expression"), "{:#?}", gate_problems(&vars));
    let bare = vars
        .replace("      - env:\n          SIGN: ${{ inputs.sign }}\n        run: bash packaging/ci/release-gate.sh\n", "")
        .replace("${{ secrets.MAILCRAFT_RELEASE_KEY }}", "x");
    assert!(has(&bare, "doesn't run `packaging/ci/release-gate.sh`"), "{:#?}", gate_problems(&bare));
    let named = ok.replace("    environment: ${{ inputs.sign && 'release' || '' }}\n", "    environment:\n      name: ${{ vars.X }}\n");
    assert!(has(&named, "by the expression"), "{:#?}", gate_problems(&named));

    // The version job's `ci-ok` check: CI's own, and nothing that lets a failure through.
    for weak in [" || true", "; set +e"] {
        let text = STARTED.replace("push'\n      - env:", &format!("push'{weak}\n      - env:"));
        assert!(has(&text, "`||` or `set +e`"), "{weak}: {:#?}", gate_problems(&text));
    }
    let anyone = STARTED.replace(" && test \"$from\" = '.github/workflows/ci.yml push'", "");
    assert!(has(&anyone, "only CI's own"), "{:#?}", gate_problems(&anyone));

    // A draft made through the REST API is a release too.
    let rest = STARTED
        .replace("gh release create v1 --draft --target \"$GITHUB_SHA\"", "gh api -X POST \"repos/$GITHUB_REPOSITORY/releases\" --input r.json");
    assert_eq!(gate_problems(&rest), Vec::<String>::new());
    let kept = rest.replace("      - run: gh api -X DELETE \"repos/r/actions/artifacts/$id\"\n", "");
    assert!(has(&kept, "doesn't delete"), "{:#?}", gate_problems(&kept));
    assert!(!makes_release("gh api -X POST \"repos/r/releases/1/assets\""));
    assert!(makes_release("gh api --method POST repos/r/releases"));

    // `actions/upload-artifact/merge` keeps artifacts too.
    let merge = "jobs:\n  a:\n    steps:\n      - uses: actions/upload-artifact/merge@0000000000000000000000000000000000000000\n        with:\n          name: x\n";
    assert!(retention("w.yml", merge).iter().any(|p| p.contains("90 days")), "{:#?}", retention("w.yml", merge));
}

/// The CodeRabbit follow-ups to #2609.
#[test]
fn the_gates_follow_up_2609() {
    let has = |text: &str, what: &str| gate_problems(text).iter().any(|p| p.contains(what));
    let ok = "on:\n  workflow_call:\njobs:\n  sign:\n    environment: ${{ inputs.sign && 'release' || '' }}\n    steps:\n      - uses: actions/checkout@0000000000000000000000000000000000000000\n        with:\n          persist-credentials: false\n      - env:\n          SIGN: ${{ inputs.sign }}\n        run: bash packaging/ci/release-gate.sh\n      - env:\n          K: ${{ secrets.MAILCRAFT_RELEASE_KEY }}\n        run: packaging/sign-sums.sh artifacts\n";
    assert_eq!(gate_problems(ok), Vec::<String>::new());

    // A REST release in any quoting, or gh's implicit POST, is a release; its assets are not.
    for c in [
        "gh api -X POST 'repos/o/r/releases' --input r.json",
        "gh api --method=post repos/o/r/releases --input r.json",
        "gh api -XPOST repos/o/r/releases",
        "gh api repos/o/r/releases -f tag_name=v1",
        "made=\"$(gh api repos/o/r/releases --input r.json)\"",
    ] {
        assert!(makes_release(c), "{c}");
    }
    for c in ["gh api 'repos/o/r/releases/1/assets' -X POST", "gh api repos/o/r/releases", "gh api -X GET repos/o/r/releases -f per_page=1"] {
        assert!(!makes_release(c), "{c}");
    }
    let rest = STARTED.replace("gh release create v1 --draft --target \"$GITHUB_SHA\"", "gh api -X POST 'repos/r/releases' --input r.json");
    let kept = rest.replace("      - run: gh api -X DELETE \"repos/r/actions/artifacts/$id\"\n", "");
    assert!(has(&kept, "doesn't delete"), "{:#?}", gate_problems(&kept));

    // The environment's name is checked, not its URL; a name by expression still is.
    let url = "jobs:\n  a:\n    environment:\n      name: staging\n      url: ${{ vars.STAGING_URL }}\n    steps:\n      - run: echo hi\n";
    assert_eq!(gate_problems(url), Vec::<String>::new());
    let inline = "jobs:\n  a:\n    environment: { url: '${{ vars.U }}', name: staging }\n    steps:\n      - run: echo hi\n";
    // (An expression in an inline map still makes the job count as signing: it could name `release`.)
    assert!(!has(inline, "by the expression"), "{:#?}", gate_problems(inline));
    let named = "jobs:\n  a:\n    environment:\n      url: https://example.org\n      name: ${{ vars.X }}\n    steps:\n      - run: echo hi\n";
    assert!(has(named, "by the expression"), "{:#?}", gate_problems(named));
    let named_inline = "jobs:\n  a:\n    environment: { name: '${{ vars.X }}', url: x }\n    steps:\n      - run: echo hi\n";
    assert!(has(named_inline, "by the expression"), "{:#?}", gate_problems(named_inline));
    let tied = ok.replace(
        "    environment: ${{ inputs.sign && 'release' || '' }}\n",
        "    environment:\n      name: ${{ inputs.sign && 'release' || '' }}\n      url: ${{ vars.U }}\n",
    );
    assert_eq!(gate_problems(&tied), Vec::<String>::new());

    // The gate's own shell overrides a default; the job's default overrides the workflow's.
    let gate_bash = |t: &str| {
        t.replace("        run: bash packaging/ci/release-gate.sh\n", "        shell: bash\n        run: bash packaging/ci/release-gate.sh\n")
    };
    let top_sh = ok.replace("jobs:\n", "defaults:\n  run:\n    shell: sh\njobs:\n");
    assert!(has(&top_sh, "`defaults:`"), "{:#?}", gate_problems(&top_sh));
    assert_eq!(gate_problems(&gate_bash(&top_sh)), Vec::<String>::new());
    let job_bash = top_sh.replace("    steps:\n", "    defaults:\n      run:\n        shell: bash\n    steps:\n");
    assert_eq!(gate_problems(&job_bash), Vec::<String>::new());
    let job_sh = ok.replace("    steps:\n", "    defaults:\n      run:\n        shell: sh\n    steps:\n");
    assert_eq!(gate_problems(&gate_bash(&job_sh)), Vec::<String>::new());
    let step_sh = gate_bash(&job_bash.replace("shell: sh\n", "shell: bash\n"))
        .replace("        shell: bash\n        run: bash packaging", "        shell: sh\n        run: bash packaging");
    assert!(has(&step_sh, "its own `shell:`"), "{:#?}", gate_problems(&step_sh));

    // CI's path decides, not merely shows up in a message.
    let block = |tail: &str| {
        STARTED
            .replace("      - run: gh api \"repos/r/commits", "      - run: |\n          gh api \"repos/r/commits")
            .replace(" && test \"$from\" = '.github/workflows/ci.yml push'", tail)
    };
    let echoed = block("\n          echo \"from .github/workflows/ci.yml\"");
    assert!(has(&echoed, "only CI's own"), "{:#?}", gate_problems(&echoed));
    let tested = block("\n          test \"$from\" = '.github/workflows/ci.yml push'");
    assert!(!has(&tested, "only CI's own"), "{:#?}", gate_problems(&tested));
    let case = |other: &str| {
        block(&format!("\n          case \"$from\" in\n            \".github/workflows/ci.yml push\") ;;\n            {other}\n          esac"))
    };
    assert!(!has(&case("*) continue ;;"), "only CI's own"), "{:#?}", gate_problems(&case("*) continue ;;")));
    assert!(has(&case("*) ;;"), "only CI's own"), "{:#?}", gate_problems(&case("*) ;;")));

    // SIGN set for the job reaches the gate and is checked as the step's would be (already so).
    let job_sign = ok
        .replace("    steps:\n", "    env: { SIGN: 'false' }\n    steps:\n")
        .replace("      - env:\n          SIGN: ${{ inputs.sign }}\n", "      - ");
    assert!(has(&job_sign, "SIGN is `false`"), "{:#?}", gate_problems(&job_sign));

    // Retention is for artifact uploads, not a step that names the action.
    let named_step = "jobs:\n  a:\n    steps:\n      - name: Check actions/upload-artifact settings\n        run: echo hi\n";
    assert_eq!(retention("w.yml", named_step), Vec::<String>::new());
    let upper =
        "jobs:\n  a:\n    steps:\n      - uses: Actions/Upload-Artifact@0000000000000000000000000000000000000000\n        with:\n          name: x\n";
    assert!(retention("w.yml", upper).iter().any(|p| p.contains("90 days")), "{:#?}", retention("w.yml", upper));
}

#[test]
fn the_macos_scripts_run_under_bash_3_2() {
    for bad in ["  local who=\"${1,,}\"", "x=${A^^}", "x=${arr[0],}", "echo ${a@Q}", "declare -A m", "mapfile -t l <f", "a |& b", "  a) x ;;&"] {
        assert_eq!(bash3("s.sh", bad).len(), 1, "{bad}");
    }
    for fine in ["echo \"${#arr[@]}\" ${a:-x,y} ${GITHUB_SHA::9} ${BASH_SOURCE[0]} ${a//,/ }", "# mapfile in a comment", "echo \"a,,b\""] {
        assert_eq!(bash3("s.sh", fine), Vec::<String>::new(), "{fine}");
    }
}

/// CodeRabbit's third pass over #2609: a SIGN the gate step inherits is checked as its own.
#[test]
fn the_gate_sees_an_inherited_sign() {
    let has = |text: &str, what: &str| gate_problems(text).iter().any(|p| p.contains(what));
    let ok = "on:\n  workflow_call:\njobs:\n  sign:\n    environment: ${{ inputs.sign && 'release' || '' }}\n    steps:\n      - uses: actions/checkout@0000000000000000000000000000000000000000\n        with:\n          persist-credentials: false\n      - env:\n          SIGN: ${{ inputs.sign }}\n        run: bash packaging/ci/release-gate.sh\n      - env:\n          K: ${{ secrets.MAILCRAFT_RELEASE_KEY }}\n        run: packaging/sign-sums.sh artifacts\n";
    assert_eq!(gate_problems(ok), Vec::<String>::new());
    let bare = |t: &str| t.replace("      - env:\n          SIGN: ${{ inputs.sign }}\n        run: bash", "      - run: bash");
    // The gate step sets none; the job or the workflow sets `false`, in any form.
    for (job, top) in [
        ("    env:\n      SIGN: 'false'\n", ""),
        ("    env:\n      SIGN: false\n", ""),
        ("    env: { SIGN: \"false\" }\n", ""),
        ("    env:\n      sign: 'false'\n", ""),
        ("", "env:\n  SIGN: 'false'\n"),
        ("", "env: { SIGN: false }\n"),
    ] {
        let text = bare(ok).replace("    steps:\n", &format!("{job}    steps:\n")).replace("jobs:\n", &format!("{top}jobs:\n"));
        assert!(has(&text, "SIGN is"), "{job}{top}: {:#?}", gate_problems(&text));
    }
    // The step's own `${{ inputs.sign }}` doesn't excuse a `false` the job sets.
    let shadowed = ok.replace("    steps:\n", "    env:\n      SIGN: 'false'\n    steps:\n");
    assert!(has(&shadowed, "SIGN is `false`"), "{:#?}", gate_problems(&shadowed));
    // The job's own input, from the job or the workflow, passes.
    let job_input = bare(ok).replace("    steps:\n", "    env:\n      SIGN: ${{ inputs.sign }}\n    steps:\n");
    assert_eq!(gate_problems(&job_input), Vec::<String>::new());
    let top_input = bare(ok).replace("jobs:\n", "env:\n  SIGN: ${{ inputs.sign }}\njobs:\n");
    assert_eq!(gate_problems(&top_input), Vec::<String>::new());
    // A whole environment from an expression could hold any SIGN.
    for env in ["    env: ${{ fromJSON(vars.E) }}\n", "    env: \"${{ fromJSON(vars.E) }}\"\n"] {
        let text = ok.replace("    steps:\n", &format!("{env}    steps:\n"));
        assert!(has(&text, "SIGN"), "{env}: {:#?}", gate_problems(&text));
    }
    let top_expr = ok.replace("jobs:\n", "env: ${{ fromJSON(vars.E) }}\njobs:\n");
    assert!(has(&top_expr, "SIGN"), "{:#?}", gate_problems(&top_expr));
    let step_expr = ok.replace("      - env:\n          SIGN: ${{ inputs.sign }}\n", "      - env: ${{ fromJSON(vars.E) }}\n");
    assert!(has(&step_expr, "SIGN"), "{:#?}", gate_problems(&step_expr));
}

/// CodeRabbit's third pass over #2609: which `ci-ok` records count is decided in one place.
#[test]
fn only_ci_on_main_gives_ci_ok() {
    let lines = |t: &str| t.lines().map(|l| l.trim().to_string()).collect::<Vec<_>>();
    let case = |pattern: &str, other: &str| lines(&format!("case \"$from\" in\n{pattern} ;;\n{other}\nesac"));
    // Qualifying: CI's own workflow, on a push to main or in the merge queue.
    for good in [
        case("\".github/workflows/ci.yml push\" | \".github/workflows/ci.yml merge_group\")", "*) continue ;;"),
        case("'.github/workflows/ci.yml merge_group')", "*) exit 1 ;;"),
        lines("test \"$from\" = '.github/workflows/ci.yml push'"),
        lines("[ \"$from\" == \".github/workflows/ci.yml merge_group\" ] || exit 1"),
    ] {
        assert!(ci_ok_only_from_ci(&good), "{good:#?}");
    }
    // Not qualifying: another event, another workflow, a path without its event, a glob, a
    // pattern that falls through, or the path in a message alone.
    for bad in [
        case("\".github/workflows/ci.yml pull_request\")", "*) continue ;;"),
        case("\".github/workflows/ci.yml push\" | \".github/workflows/ci.yml pull_request\")", "*) continue ;;"),
        case("\".github/workflows/other.yml push\")", "*) continue ;;"),
        case("\".github/workflows/ci.yml push\" | *)", "*) continue ;;"),
        case("\".github/workflows/ci.yml push\")", "*) ;;"),
        case("\".github/workflows/ci.yml push_x\")", "*) continue ;;"),
        lines("test \"$from\" = .github/workflows/ci.yml"),
        lines("test \"$from\" = '.github/workflows/ci.yml pull_request'"),
        lines("test \"$from\" = '.github/workflows/ci.yml push' || test \"$from\" = .github/workflows/x.yml"),
        lines("echo \"from .github/workflows/ci.yml push\""),
        lines("printf '%s\\n' '.github/workflows/ci.yml push'\nprintf 'test x = y'"),
        lines("echo \"::error::not from '.github/workflows/ci.yml push'\"\n*) continue ;;"),
        Vec::new(),
    ] {
        assert!(!ci_ok_only_from_ci(&bad), "{bad:#?}");
    }
    // The workflow's own step, as the version job runs it, qualifies.
    let release = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../.github/workflows/release.yml")).unwrap();
    assert!(gate_problems(&release).iter().all(|p| !p.contains("only CI's own")), "{:#?}", gate_problems(&release));
}
