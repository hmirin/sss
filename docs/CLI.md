# CLI Reference

All client commands return JSON. No client configuration file or login step is required.

## Update Notices

After a successful server-contacting command, sss compares the CLI and server versions with the latest stable release. Notices appear in a top-level `info` array in JSON and as one line per notice on stderr. Failed commands do not include notices. `SSS_NO_UPDATE_NOTICE=1` suppresses CLI checks and notices. The CLI first uses `X-SSS-Latest-Version` from the server, then a six-hour cache at `~/.cache/sss/update-check.json`, and checks the release redirect itself when neither is available. After a failed check it waits an hour before trying again, and keeps using the last known release in the meantime; lookup failures never change a command's result.

The server checks at startup and every six hours. Use `sss serve --update-check off` or `SSS_UPDATE_CHECK=off` to disable its checks and both release-check headers; the default is on. Set `SSS_RELEASE_URL` to a release redirect URL for a testing or mirror setup. It defaults to `https://github.com/hmirin/sss/releases/latest`; plain HTTP is accepted only for loopback hosts.

When an `info` entry has code `UPDATE_AVAILABLE` or `SERVER_UPDATE_AVAILABLE`, show the reported versions and ask the user before updating. Never update automatically.

## Connection and Authentication

| Option | Environment | Default |
|---|---|---|
| `--upstream URL` | `SSS_UPSTREAM` | `http://localhost:8080` |
| `--basic_auth USER:PASS` | `SSS_BASIC_AUTH` | No credentials |
| `--project ID` | — | Required for project operations |

Flags override environment variables. Project selection is explicit and never follows the last-created project. Credentials are not saved. HTTP and HTTPS origins are supported; supply HTTPS when credentials cross a network.

## Create and List

```sh
sss new --name hello
sss list
sss list --closed
sss new --name public --basic_auth_view none --basic_auth_write none
sss new --name small --max-storage 500MiB
sss new --name review --comments on
sss new --config project.json
sss new --config -
```

`new` returns `id`, `url`, `expires_in_seconds`, `expires_at`, `on_expire`, `comments`, and `events`. Page comments default to off; use `--comments on` to enable them at creation. `--comments` accepts `on` or `off`. Both `--basic_auth_view` and `--basic_auth_write` accept `inherit`, `none`, or `username:password`; omitting the viewing rule uses the server's `--default-view-auth` setting, and omitting the editing rule uses `inherit`. These set project policy. `--basic_auth` authenticates the request.

`list` returns project entries with `id`, `name`, `version`, `expires_in_seconds`, `expires_at`, `on_expire`, `comments`, and `events`. `list --closed` returns closed projects and expired projects retained by policy, with `state` and `closed_at`; delete-policy expired projects are omitted.

JSON config accepts `events`, `name`, `expires_in`, `max_storage`, `comments`, and `auth.view` / `auth.write`. Each auth object has `mode: inherit`, `mode: none`, or `mode: basic` with `username` and `password`. Explicit flags override the corresponding JSON fields. New projects default to a 500 MiB charged-storage quota across all versions.

Creation and listing require Server Write. Authentication, expiration and quota overrides on creation require Admin. See [Access levels](../README.md#access-levels).

## Publish

```sh
sss upload index.html assets/style.css --project ID
sss sync ./public --project ID --dry-run
sss sync ./public --project ID
sss delete old.html --project ID
```

`upload` adds/replaces relative paths from the working directory; `sync` mirrors a directory including deletions. File deletion publishes a new snapshot. SHA-256 comparison avoids resending unchanged content. A no-op upload/sync returns `unchanged: true` and keeps the current version; an initial empty sync creates version 1.

Dry-run returns `added`, `modified`, and `deleted` paths without creating a version. Publication returns `project`, `version`, `revision`, `url`, `version_url`, and `expires_at`.

`.sssignore` follows gitignore syntax. Hidden paths, `node_modules`, `target`, `.pem`, and `.key` files are excluded. Symlinks are rejected. The top-level `versions/` and `_sss/` paths are reserved. Use relative asset URLs.

Limits per snapshot: 50 MiB decoded content, 5,000 files, 1,024 bytes per relative UTF-8 path. HTTP request limit: 72 MiB. Retained versions consume disk until explicitly deleted. Quota defaults are 500 MiB per project and 10 GiB across the server. Quota usage reserves 4 KiB per project for metadata, 64 KiB per version, 4 KiB per directory, and 4 KiB per file plus its content rounded up to 4 KiB. This bounds empty projects, empty versions, and tiny-file uploads; it is a conservative accounting value, not measured disk allocation. Other data-dir files are outside the quota.

## Versions and Deletion

```sh
sss versions --project ID
sss rollback 1 --project ID
sss delete-version 2 --project ID
sss delete --project ID
```

Versions are increasing integers starting at 1 and are never reused. Rollback changes the current version and concurrency token. The current version cannot be deleted. Whole-project deletion removes all versions and access settings.

Rollback returns project metadata, including `expires_in_seconds`, `expires_at`, and `on_expire`.

Every snapshot uses current project authentication. Publication is atomic on the server; separate browser requests spanning an update can still observe different versions. Use a fixed version URL when you need a stable snapshot.

## Change Project Settings

```sh
sss config --project ID --basic_auth_view none
sss config --project ID --basic_auth_write inherit
sss config --project ID --max-storage 500MiB
sss config --project ID --comments on
sss config --project ID --comments off
sss config --project ID --config project-auth.json
```

The JSON object contains `auth` just as on creation. Only supplied fields change. Project Write can change name, comments and events. Other settings require Admin. Use `--name` to rename a project, `--expires-in` to set its idle lifetime or `none` to disable expiration, and `--max-storage` to change the charged-storage quota. Size values are positive whole numbers followed by `B`, `KiB`, `MiB`, or `GiB`. Lowering the limit below current usage keeps existing versions but blocks further publication until space is freed or the limit is raised.

## Close and Resume

```sh
sss close --project a1b2c3
sss list --closed
sss resume --project a1b2c3
sss resume --project a1b2c3 --expires-in 30d
sss resume --project a1b2c3 --expires-in none
```

Project Write can close and resume. Listing requires Server Write. Overriding the lifetime requires Admin. `close` hides the project from its URLs and project APIs without changing its expiration policy or content. `list --closed` shows closed projects and expired projects with `on_expire=retain`; expired delete-policy projects are omitted. `resume` restores a closed or retained expired project at the same URL and version. It resets an existing lifetime from the current time; `--expires-in` replaces that lifetime and `none` removes it. Resuming an open, unexpired project does nothing, even when the flag is supplied. An expired delete-policy project cannot be resumed and returns an error.

## Server

```sh
sss serve
sss serve --listen 127.0.0.1 --port 8080 --data-dir /var/lib/sss --public-url https://sss.example
sss serve --max-total-storage 10GiB
```

| Option | Environment | Default |
|---|---|---|
| `--listen` | `SSS_LISTEN` | `127.0.0.1` |
| `--default-expires-in` | `SSS_DEFAULT_EXPIRES_IN` | `none` |
| `--default-view-auth` | `SSS_DEFAULT_VIEW_AUTH` | `inherit` |
| `--request-timeout-seconds` | `SSS_REQUEST_TIMEOUT_SECONDS` | `180` |
| `--max-total-storage` | `SSS_MAX_TOTAL_STORAGE` | `10GiB` |
| `--port` | `SSS_PORT` | `8080` |
| `--data-dir` | `SSS_DATA_DIR` | `~/.sss` |
| `--public-url` | `SSS_PUBLIC_URL` | `http://localhost:<port>` |

`--default-view-auth` accepts `inherit` or `none`. It supplies the viewing rule when `new` omits `auth.view`, including when `auth` contains only `write`. Explicit `inherit`, `none`, and project-specific Basic credentials override this default. The rule is saved at creation; changing the server default does not change existing projects. Editing still defaults to `inherit`. Use `none` to allow credential-free viewing within the server's network boundary while requiring shared credentials for administration and inherited editing.

The request timeout includes receiving the body. When it expires, the server returns HTTP 408 and releases the request's concurrency slot. Set a higher value if legitimate uploads need more than three minutes.

Before restarting an upgraded server, convert any single `SSS_BASIC_AUTH_WRITE` value to a JSON array of strings, for example `["one:example-a","two:example-b"]`. The server rejects the old single-string format. Remove entries and restart to revoke individual grants. Use `[]` to revoke all server writers. Keep Admin configured. See [deployment](DEPLOYMENT.md) for environment file quoting.

Only `serve --basic_auth_write` takes the array. The `new` and `config` commands still take one project rule (`inherit`, `none` or `username:password`). Each client authenticates with one credential.

`SSS_BASIC_AUTH` configures Admin. With Admin set, `sss serve --basic_auth_write` (`SSS_BASIC_AUTH_WRITE`) grants Server Write and `sss serve --basic_auth_view` (`SSS_BASIC_AUTH_VIEW`) grants inherited View. A project view password replaces inherited View. Admin and Server Write retain access across projects. Only hashes of project passwords are stored; server environment credentials are hashed in memory.

## Embedded Skill and Update

```sh
sss --skill
sss update --check
sss update
```

`--skill` prints the bundled skill and requires no server. `update` fetches the latest stable GitHub release for the current target, verifies its attested checksum manifest and archive, checks the new executable, and atomically replaces the binary. It does not execute a downloaded installer script.

Registered sss skills under `~/.agents`, `~/.claude`, and `CODEX_HOME` (default `~/.codex`) are always replaced with the version from the binary, even when the binary is already current. If an installed skill matches neither the previous nor the new version, its content is saved under `${XDG_CACHE_HOME:-~/.cache}/sss/skill-backups` first, and `skills_backed_up` in the output pairs each skill with its backup. Custom paths require manual refresh. `--check` makes no local changes. `GH_TOKEN` is supported for private GitHub release access and is distinct from server Basic authentication.

A server already running continues to use its old executable until restarted. Signature, download, extraction, or candidate verification failures leave the installed binary unchanged. Skill replacement failures after a binary update are reported separately.

## Inspect and Diagnose

```sh
sss info --project a1b2c3
sss doctor
sss doctor --project a1b2c3
sss diff ./public --project a1b2c3
```

`info` returns the project URL, current version, current file count and bytes, total file payload `storage_bytes` across versions, charged `quota_used_bytes`, `max_storage_bytes`, viewing/editing policies, `expires_in_seconds`, `expires_at`, `comments`, `events`, and `open_comments`. It requires editing access and never returns passwords or hashes. `expires_in_seconds` is the idle lifetime, or `null` for no expiration. `expires_at` is a Unix timestamp in seconds, or `null` for no expiration. `/api/status` returns server `quota_used_bytes` and `max_total_storage_bytes` to shared administrators.

## Page Comments

```sh
sss comments --project ID
sss comments --project ID --status all
sss comments --project ID --wait 30m
sss comments reply 12 --project ID --body "Shortened the title in v4."
sss comments resolve 12 --project ID --fixed-in 4 --message "Fixed in v4."
sss comments reopen 12 --project ID --message "Still wraps on mobile."
sss comments delete 12 --project ID --reply 3
sss comments delete 12 --project ID
```

Bare `sss comments` lists open threads, each with its `replies`. `--status` accepts `open`, `resolved`, or `all`. `reply`, `resolve`, and `reopen` post as `Publisher` unless `--author` names someone else. Resolving with `--fixed-in` records the published version that contains the fix; without it, `fixed_in` is null. `--message` leaves text with the resolve or re-open entry. Reopening clears `fixed_in`. `delete` removes a thread with all its replies, or one reply with `--reply`. Listing and updating comments require project editing access and continue to work while comments are disabled. Viewer comments are disabled by default and can be enabled or disabled with `sss config --project ID --comments on|off`.

`--wait DURATION` checks immediately, then polls every second until an open thread needs the publisher: the latest message is from a viewer. It prints those threads and exits. Reply or resolve before waiting again; a thread you have not answered returns at once. When the duration elapses, `comments` is empty and the exit status is zero. `open` still counts every open thread. A duration is required, and `--wait` cannot be combined with `--status`. Authentication and transport failures exit nonzero.

`doctor` reports the selected upstream, client/server versions, reachability, authentication checks, and an `update` object containing `cli`, `server`, `latest`, `checked_at`, and `source` (`server`, `cache`, `cli`, or `null`). `checked_at` is Unix seconds for the check result shown; when `source` is `server`, the CLI reads `X-SSS-Latest-Checked-At` even when checking a project with project-only credentials. Without a project it checks shared administration access; with `--project` it checks editing access to that project. It makes no changes and exits nonzero when a check fails.

`diff` compares local files with the current published snapshot without publishing. Its JSON includes added, modified, and deleted paths and unified text patches. Binary/non-UTF-8 files and file pairs larger than 1 MiB report sizes with `content_omitted: true`. It uses editing credentials even when viewing has a separate password. If the published revision changes during comparison, retry the command.

## Viewer events

```sh
sss new --name palette --events on
sss config --project ID --events on
sss events --project ID --after 17
sss events --project ID --after 17 --wait 30s
```

Events default to off. Enable them independently of comments and publish a version with a question manifest. Listing requires editing access. The CLI makes one immediate GET by default (`--after` defaults to 0). With `--wait`, it polls the same cursor locally for up to the given duration. A nonempty batch returns immediately on detection. An idle deadline returns `{"events":[],"next":17}` for this example. Authentication and transport failures exit nonzero. Read results do not consume them. Use the returned cursor after processing to advance through all available pages. See [Viewer events](API.md#viewer-events) for the HTTP contract.

## Watch a Directory

```sh
sss sync ./public --project a1b2c3 --watch
```

Publish once, then watch for local changes until Ctrl-C. Changes are polled every 250 ms and published after 750 ms of quiet, grouping bursts into one version. Existing exclusions and `.sssignore` apply. Identical content does not create a version. Each publication prints one JSON object on its own line; diagnostics go to stderr. `--watch` cannot be combined with `--dry-run`.

An unreadable or missing source directory is not published; watching resumes when it can be read. A server error or revision conflict stops the watcher so you can inspect the problem before retrying. Watch keeps the local directory authoritative when publishing a new batch; coordinate with other editors of the same project.

## Project Expiration

Choose a default lifetime for newly created projects on the server:

```sh
sss serve --default-expires-in 7d
# Or set SSS_DEFAULT_EXPIRES_IN=7d in the server environment.
```

Override it when creating a project, or change it with the same `config` command used for authentication:

```sh
sss new --name preview --expires-in 1d
sss config --project a1b2c3 --expires-in 30d
sss config --project a1b2c3 --expires-in none
sss config --project a1b2c3 --name hello --basic_auth_view none --expires-in 7d
```

Durations are positive whole numbers with `s`, `m`, `h`, `d`, or `w`; `none` disables expiration. JSON configuration accepts `"expires_in": "7d"` or `"expires_in": "none"`; CLI flags override JSON values.

The deadline is the lifetime after the latest successful publish, rollback, or resume. Setting `expires_in` restarts it; `none` removes expiration. Name or authentication changes, reads, and deleting an old version do not renew it. Omitting the setting on `new` uses the server default, which is `none` unless configured. Omitting it on `config` preserves the current lifetime and deadline. Changing the server default never changes existing projects. Setting a lifetime requires Admin.

Choose what cleanup does with expired content:

```sh
sss new --name preview --expires-in 1d --on-expire delete
sss new --name archive --expires-in 1d --on-expire retain
sss config --project a1b2c3 --on-expire retain
sss serve --default-on-expire retain
# Or set SSS_DEFAULT_ON_EXPIRE=retain in the server environment.
```

`delete` removes the entire expired project and all its versions. `retain` keeps its files, versions, metadata, and exact deadline in server storage. Both policies make content and static URLs unavailable at the deadline, including images and fixed versions. Expired projects disappear from the default `list`, and shared administrator credentials cannot access their content. `list --closed` shows retained expired projects, and `resume` brings one back at the same URL.

JSON configuration accepts `"on_expire": "delete"` or `"on_expire": "retain"`. CLI flags override JSON values. New projects inherit the server default when the field is omitted or `null`. The product default is `delete`. Config omission or `null` preserves the project's policy. Changing only `on_expire` does not renew the deadline. The policy persists when expiration is disabled and applies if a lifetime is set again. Setting the server default changes only future projects and does not introduce a lifetime.

Admin can permanently delete a closed or retained expired project without resuming it using `sss delete --project ID`. Without a configured Admin, the project write rule still applies. Expired projects with `on_expire=delete` return 404 and are removed by cleanup.

Cleanup runs on startup and every 30 seconds and removes only expired projects with `on_expire=delete`; failed filesystem cleanup is retried. Retained expired projects and their metadata and version reserves remain charged against the server quota after restart. Use `info` or `list` to inspect `on_expire` and deadlines before they expire. `doctor` without a project reports `default_on_expire` and `default_expires_in_seconds` in its server administration check.

The server creates SQLite stores in format 8 and upgrades formats 6 and 7 at startup. The upgrade disables viewer events on existing projects and turns existing comments into threads without an author name. Older servers reject the upgraded store. Back up a stopped server before upgrading if you may need to roll back.
