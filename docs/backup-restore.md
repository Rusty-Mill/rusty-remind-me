# SQLite backup and recovery

Use this procedure for the current SQLite node. The [historical drill](archive/engine-recovery.md) tested the retired engine. For an old engine backup see [migration](reference/cli.md#13-the-retired-engine-store).

## Capture a complete backup

Confirm the configured [node path](operations/storage.md) before running the command. Save stdout as a new JSON receipt in a private directory. The examples use Bash.

```bash
receipt=$(mktemp) || exit 1
rusty-remind-me admin backup > "$receipt" || exit 1
cat "$receipt"
```

Read the returned path and package outcomes. Keep the receipt with the backup. The main directory ends in `.sqlite` and contains a checked `VACUUM INTO` copy of `remind_me.sqlite3`. Keep siblings with the same timestamp together.

| Suffix | Contents |
| --- | --- |
| `.dialogs` | Dialog database, blobs and manifest |
| `.artifacts` | Artifact database, blobs and manifest |
| `.docs` | Document revisions and manifest, with bodies in SQLite |

A store that never existed can have no package. Investigate any failed package before relying on a backup. The main copy can succeed independently. Retention keeps ten backups and prunes package families separately. Preserve a complete copy outside the rotation. Separately protect the raw transcript archive, wiki files, configuration and credentials. Check any cloud upload outcome independently.

## Check and rehearse recovery

Set `backup` to the exact main directory from the receipt. Use an existing private parent and a **new, nonexistent** destination. These commands operate on backup files and leave the live node alone.

```bash
backup='/path/to/backups/manual-<timestamp>.sqlite'
new_node='/path/to/private/recovery-test'
rusty-remind-me store check --backup "$backup" --receipt "$receipt" || exit 1
rusty-remind-me store restore "$backup" --into "$new_node" --receipt "$receipt" || exit 1
```

Stop on any finding. Checks include SQLite integrity, foreign keys and body hashes. The receipt checks expected packages and counts. It identifies the main backup by filename and does not authenticate contents. Without it, a missing sibling can go unnoticed. Use `store verify PACKAGE` to diagnose one package.

Restore checks the input before creating a node, then checks the result. Expect `memory.sqlite/` and, when present, `memory.db.dialogs/`, `memory.db.artifacts/` and `memory.db.docs/`. Verify representative records from each expected store. Record the binary version, backup timestamp, package counts and findings. On a separate disposable copy, withhold one expected package and confirm the receipt check fails.

## Switch over and roll back

Pause writers and take a final backup. Repeat the checks and restore into a fresh destination. Stop services before switching their configuration. Preserve the previous node and settings. Set `REMIND_ME_MCP_DIR` to the restored directory and remove any overriding `REMIND_ME_DB_PATH` or point it at the new directory’s `memory.db`. Restore separately managed files as needed.

With the daemon stopped, run `rusty-remind-me store check` against the new configuration. Start services and check `remind_me_server_status` and representative reads before reopening writes. If validation fails, stop services and revert to the saved configuration and original node. Preserve any intervening writes for reconciliation.
