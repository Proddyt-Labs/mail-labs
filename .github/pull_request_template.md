<!-- See CONTRIBUTING.md › The pull request. -->

Closes #

<!-- A feature in several parts: start with "Builds on #<n>" and keep this a draft until that part is merged. -->

## What changes for the person using MailCraft


## How it was checked


## Security baseline

<!-- Whoever raises the pull request goes through the "Security baseline gate" in AGENTS.md first,
     against docs/casa-requirements.md, and fills this in. No affected ID in a standard: say why. -->

```
Security baseline: PASS | BLOCKED | INCOMPLETE
CASA affected: <ID: before -> after, evidence>
DASA affected: <ID: before -> after, evidence>
Checks run: <command, exit status>
Not verified: <items, or none>
Existing gaps (not blocking): <FAIL and UNKNOWN IDs; mark the newly found>
```

- [ ] `cargo xtask ci` passes
- [ ] A crash or data-loss fix has its regression test
- [ ] I went through the security baseline gate ([AGENTS.md](../AGENTS.md), [docs/casa-requirements.md](../docs/casa-requirements.md)) before raising this: what it introduces meets every CASA and DASA requirement it touches, it erodes none (no status lowered, no evidence removed, no N/A widened), the rows are updated, and problems that were there before are highlighted
- [ ] "Allow edits by maintainers" is ticked (the box beside Create pull request)
- [ ] I have signed the [CLA](../CLA.md), or will by commenting on this pull request
