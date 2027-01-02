# sss — Simple Static Server

**Publish what your agent builds.**

A dead-simple static site server and publishing system for agent-based workflows.
View artifacts created by Codex, Claude, or other agents from any computer or mobile device.

- One binary: both the server and CLI.
- Versions: every update creates a new numbered version. Roll back to any previous version.
- Project access: close projects and resume closed or retained expired projects.
- Viewer events: receive structured answers from a published page and poll for them from the CLI.
- Page comments: mark elements on published pages, discuss them in threads, and track fixes through the CLI.
- Authentication: optional Basic authentication for administration, viewing, and editing.

## Quick Start

Install the `sss` command with Cargo:

```sh
cargo install simple-static-server --locked
```

> [!TIP]
> TL;DR: Just ask your agent to:
> ```text
> Install sss by following these instructions: https://combinatrix.ai/sss/installation.md
> ```

Start a server:

```sh
sss serve
```

In another terminal, create a project:

```sh
sss new --name hello
```

```json
{
  "id": "a1b2c3",
  "url": "http://localhost:8080/s/a1b2c3/"
}
```

Create a file and publish it, using the project ID returned above:

```sh
mkdir -p public
echo hello > public/index.html
sss sync ./public --project a1b2c3
```

Fetch the published page:

```sh
curl http://localhost:8080/s/a1b2c3/
```

```text
hello
```

You can also open the URL in a browser. Run the same sync command whenever you want to publish an update.

> [!WARNING]
> Use relative asset paths such as `assets/style.css`, not `/assets/style.css`, so pages work under both project and version URLs.
> sss serves static HTML, CSS, JavaScript, and other files. It does not run application backends.

## Upstream Server

By default, the CLI connects to `http://localhost:8080`.
To use another server, set `SSS_UPSTREAM`:

```sh
export SSS_UPSTREAM=https://somewhere
sss new --name hello
sss sync ./public --project a1b2c3
```

Or pass `--upstream` to individual commands:

```sh
sss new --upstream https://somewhere --name hello
sss sync ./public --upstream https://somewhere --project a1b2c3
```

`--upstream` takes precedence over `SSS_UPSTREAM`. Neither is required for local use.

## Listing and Deleting Projects

List projects on the selected server:

```sh
sss list
```

Use a project's ID from the JSON response with `--project`.

Delete a project, including all its files, versions, and access settings:

```sh
sss delete --project a1b2c3
```

To delete only selected files, specify their paths:

```sh
sss delete old.html assets/old.css --project a1b2c3
```

File deletion publishes a new version; previous versions remain available. Whole-project deletion cannot be undone through sss.

Listing requires Server Write. Deleting files requires Project Write. Deleting the entire project requires Admin. Supply credentials with `--basic_auth` or `SSS_BASIC_AUTH`.

## Uploading Files

`sync` makes the project match the directory, including removing files that are no longer present. Preview the changes with `--dry-run`. Use `upload` to add or replace files without removing other files:

```sh
sss sync ./public --project a1b2c3 --dry-run
```

```json
{
  "project": "a1b2c3",
  "dry_run": true,
  "added": ["assets/style.css"],
  "modified": ["index.html"],
  "deleted": ["old.html"]
}
```

Publish the changes:

```sh
sss sync ./public --project a1b2c3
```

```json
{
  "project": "a1b2c3",
  "version": 2,
  "url": "http://localhost:8080/s/a1b2c3/",
  "version_url": "http://localhost:8080/s/a1b2c3/versions/2/"
}
```

You can also upload individual files without affecting the rest of the project:

```sh
sss upload index.html assets/style.css --project a1b2c3
```

```json
{
  "project": "a1b2c3",
  "version": 3,
  "url": "http://localhost:8080/s/a1b2c3/",
  "version_url": "http://localhost:8080/s/a1b2c3/versions/3/"
}
```

Updates compare file hashes, transfer changed files, and switch the published version only after the complete file set is ready. Concurrent changes are checked so a stale update cannot silently overwrite a newer one.

## Collect a choice from a page

Create a project with `sss new --name palette --events on`. Publish these two files together using `sss sync ./public --project ID`.

**public/sss-events.json**

```json
{"questions":{"palette":{"choices":["indigo","pine"]}}}
```

**public/index.html**

```html
<button id="pick">Choose indigo</button>
<output id="status"></output>
<script type="module">
  const pick = document.querySelector("#pick");
  const status = document.querySelector("#status");
  const url = document.querySelector('meta[name="sss-events-url"]').content;
  const clientId = crypto.randomUUID();

  pick.onclick = async () => {
    pick.disabled = true;
    try {
      const response = await fetch(url, {
        method: "POST",
        headers: {"Content-Type": "application/json"},
        body: JSON.stringify({question: "palette", value: "indigo", client_id: clientId})
      });
      if (!response.ok) throw new Error(String(response.status));
      status.textContent = "Choice received.";
    } catch {
      status.textContent = "Could not confirm your choice. Try again.";
      pick.disabled = false;
    }
  };
</script>
```

Open the page over HTTPS or localhost. The injected URL identifies the version the server delivered, even if the current version changes before the click. The page uses its viewing access to submit. The publisher uses editing access to read results:

```sh
sss events --project ID --after 0 --wait 30s
```

The CLI prints one batch and exits. It checks immediately, then polls until it finds events or the deadline expires. Save `next` after processing the batch and pass it as `--after` on the next call. Omit `--wait` for a single check. [API and limits](docs/API.md#viewer-events).

## Versions

Every published update creates a new version, numbered `1`, `2`, `3`, and so on:

```text
/s/a1b2c3/              Current version
/s/a1b2c3/versions/1/   Version 1
/s/a1b2c3/versions/2/   Version 2
```

Share the project URL to show the current version, or a version URL to show a specific snapshot. Assets are part of the snapshot, so relative links within a version stay on that version.

Rollback changes which version the project URL serves. It does not rewrite an existing version or reuse a version number. Old versions can be deleted, but the current version cannot be deleted until another version is selected. A deleted version URL no longer serves its content.

All versions use the project's current authentication settings. Changing a password also changes access to older versions.

## Inspect and Diagnose

```sh
sss info --project a1b2c3
sss doctor
sss doctor --project a1b2c3
sss diff ./public --project a1b2c3
```

`info` returns the project URL, current version, current file count and bytes, total stored bytes across versions, viewing/editing policies, `expires_in_seconds`, `expires_at`, and `on_expire`. It requires editing access and never returns passwords or hashes. `expires_in_seconds` is the idle lifetime, or `null` for no expiration. `expires_at` is a Unix timestamp in seconds, or `null` for no expiration. `on_expire` is `delete` or `retain`.

`doctor` reports the selected upstream, client/server versions, reachability, and authentication checks as JSON. Without a project it checks shared administration access; with `--project` it checks editing access to that project. It makes no changes and exits nonzero when a check fails.

`diff` compares local files with the current published snapshot without publishing. Its JSON includes added, modified, and deleted paths and unified text patches. Binary/non-UTF-8 files and file pairs larger than 1 MiB report sizes with `content_omitted: true`. It uses editing credentials even when viewing has a separate password. If the published revision changes during comparison, retry the command.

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

The deadline is the lifetime after the latest successful publish, rollback, or resume. Setting `expires_in` restarts it; `none` removes expiration. Name or authentication changes, reads, and deleting an old version do not renew it. Omitting the setting on `new` uses the server default, which is `none` unless configured. Omitting it on `config` preserves the current lifetime and deadline. Changing the server default never changes existing projects.

Choose what cleanup does with expired content:

```sh
sss new --name preview --expires-in 1d --on-expire delete
sss new --name archive --expires-in 1d --on-expire retain
sss config --project a1b2c3 --on-expire retain
sss serve --default-on-expire retain
# Or set SSS_DEFAULT_ON_EXPIRE=retain in the server environment.
```

`delete` removes the entire expired project and all its versions. `retain` keeps its files, versions, metadata, and exact deadline in server storage. Both policies make content and static URLs unavailable at the deadline, including images and fixed versions. Closed projects are unavailable in the same way. Default `list` omits closed and expired projects; `list --closed` shows closed and retained expired projects. Resume can restore a closed or retained expired project, but not an expired delete-policy project.

JSON configuration accepts `"on_expire": "delete"` or `"on_expire": "retain"`. CLI flags override JSON values. New projects inherit the server default when the field is omitted or `null`. The product default is `delete`. Config omission or `null` preserves the project's policy. Changing only `on_expire` does not renew the deadline. The policy persists when expiration is disabled and applies if a lifetime is set again. Setting the server default changes only future projects and does not introduce a lifetime.

Admin can permanently delete a closed or retained expired project without resuming it using `sss delete --project ID`. Without a configured Admin, the project write rule still applies. Expired projects with `on_expire=delete` return 404 and are removed by cleanup.

Cleanup runs on startup and every 30 seconds and removes only expired projects with `on_expire=delete`; failed filesystem cleanup is retried. Retained expired projects continue to consume disk. Use `info` or `list` to inspect `on_expire` and deadlines before they expire. `doctor` without a project reports `default_on_expire` and `default_expires_in_seconds` in its server administration check.

## Authentication (Optional)

By default, no authentication is required. Anyone who can reach the server can create, edit, and delete projects.

To protect the server, set one username and password:

```sh
export SSS_BASIC_AUTH='user:example-password'
sss serve
```

### Access levels

Each level includes the operations below it. Server Write covers **every project**, including projects with their own passwords. Project Write covers one project. Use `--project ID` on project commands.

| Minimum access | Operation | Command or URL |
|---|---|---|
| Admin | Inspect server settings | `sss doctor` |
| Admin | Delete a whole project or a non-current version | `sss delete --project ID` (no files), `sss delete-version N` |
| Admin | Set passwords, quota or expiration policy | `sss new` or `sss config` with `--basic_auth_view`, `--basic_auth_write`, `--max-storage`, `--expires-in` or `--on-expire` |
| Admin | Resume with a different lifetime | `sss resume --expires-in DURATION` |
| Server Write | Create with server defaults, list active or closed projects | `sss new`, `sss list`, `sss list --closed` |
| Project Write | Inspect a project and compare files | `sss info`, `sss doctor --project ID`, `sss diff DIR` |
| Project Write | Publish or delete files | `sss upload FILE...`, `sss sync DIR` (including `--watch` and `--dry-run`), `sss delete FILE...` |
| Project Write | List versions or restore a snapshot | `sss versions`, `sss rollback N` |
| Project Write | Take a project offline or restore it with the same lifetime | `sss close`, `sss resume` |
| Project Write | Rename or toggle feedback | `sss config --name NAME`, `--comments on/off`, `--events on/off` |
| Project Write | Manage comments as publisher and read events | `sss comments` (including `reply`, `resolve`, `reopen`, `delete`), `sss events` |
| View | Read current and fixed pages, use enabled page comments and submit events | `/s/ID/`, `/s/ID/versions/N/` |

Set `SSS_BASIC_AUTH` on the server for Admin. Optionally set `SSS_BASIC_AUTH_WRITE` for Server Write and `SSS_BASIC_AUTH_VIEW` for View on projects with inherited viewing. Both require Admin to be configured. Use distinct credentials. On the client, pass the chosen credential via `SSS_BASIC_AUTH` or `--basic_auth` at any level.

The server expects a JSON array for `SSS_BASIC_AUTH_WRITE` (also `sss serve --basic_auth_write`). **Breaking change:** replace a single `user:password` with `["user:password"]` before upgrading. For example, in a systemd environment file:

```ini
SSS_BASIC_AUTH_WRITE='["publisher-a:example-one","publisher-b:example-two"]'
```

Use a unique username per writer, distinct from Admin and View. Add or remove entries and restart the server to apply changes. An empty array disables all Server Write credentials. Project access rules and content stay unchanged. Each client still sets `SSS_BASIC_AUTH` to its own single `user:password` string. Keep secrets out of shell history and source control.

A server writer can set the name, comments and events at creation. Admin-only fields require Admin even when mixed with other fields or supplied through `--config`. The server rejects the whole request if access is insufficient. Local commands such as `serve`, `update` and `--skill` use local OS permissions.

> [!WARNING]
> Without `SSS_BASIC_AUTH`, anyone who can reach the server can change project passwords, close projects and resume them, even when project editing requires a password. Use this mode only on trusted networks. In this mode, deleting projects and versions still checks the project's write rule.
>
> When upgrading, project writers gain page access, close/resume and feedback settings. If you set `SSS_BASIC_AUTH` on the server, scripts that delete entire projects or old versions must now use Admin credentials. Review projects with anonymous editing before upgrading. Anonymous editing alone does not unlock password-protected pages, but editors can already retrieve snapshot files.

New projects inherit the server rules by default. To make new projects viewable without credentials while keeping inherited editing protected, start the server with `sss serve --default-view-auth none` or set `SSS_DEFAULT_VIEW_AUTH=none`. This changes only the viewing rule of new projects that omit it. Explicit project rules and existing projects are unchanged. The configured network boundary still applies.

> [!CAUTION]
> Use HTTPS when sending Basic authentication credentials over a network. Basic authentication does not encrypt credentials. See [Hosting](#hosting).

### Per-Project Settings

New projects inherit the server's shared Basic authentication for editing. Viewing uses the server's `--default-view-auth` setting, which defaults to `inherit`. Set project access rules directly when creating a project:

```sh
sss new --name hello --basic_auth_view none --basic_auth_write none
```

Each option accepts `inherit`, `none`, or `username:password`:

| Value | Behavior |
|---|---|
| `inherit` | Use the server rules for this operation, even when the viewing default is `none`. |
| `none` | Allow the operation without authentication. |
| `username:password` | Set project-specific Basic authentication for the operation. |

For example, allow anyone to view the project while requiring a project-specific password for editing:

```sh
sss new --name hello \
  --basic_auth_view none \
  --basic_auth_write editor:example-project-password
```

If project creation itself requires authentication, supply that separately:

```sh
sss new --name hello \
  --basic_auth user:example-password \
  --basic_auth_view none \
  --basic_auth_write none
```

`--basic_auth` authenticates the creation request. `--basic_auth_view` and `--basic_auth_write` configure access to the new project; they do not authenticate the request.

You can also provide the same project settings as JSON:

```json
{
  "name": "hello",
  "auth": {
    "view": { "mode": "none" },
    "write": {
      "mode": "basic",
      "username": "editor",
      "password": "example-project-password"
    }
  }
}
```

```sh
sss new --config project.json
```

Explicit `--basic_auth_view` and `--basic_auth_write` options override the corresponding JSON settings. If neither a CLI option nor a JSON setting supplies a viewing rule, creation uses the server's `--default-view-auth` setting. An omitted editing rule uses `inherit`.

| Mode | Behavior |
|---|---|
| `inherit` | Use server credentials for this operation, or allow anonymous access if Admin is unset. |
| `none` | Explicitly disable authentication for this project operation, even if a server default is set. |
| `basic` | Use the project's specified username and password. |

A project's write password also opens its pages. A project view password replaces inherited viewer access and grants no editing rights. Keep Admin and Server Write passwords out of viewing browsers.

Keep configuration files containing passwords out of repositories and published directories. Use `--config -` to read JSON from standard input instead of a file. Server-side passwords are stored as hashes.

### Authenticating CLI Requests

Every CLI command uses the same `--basic_auth` flag. The server decides whether the supplied credentials authorize the requested operation:

```sh
sss new --name hello --basic_auth user:example-password
sss sync ./public --project a1b2c3 \
  --basic_auth editor:example-project-password
```

For repeated use, supply the shared credentials through the environment:

```sh
export SSS_BASIC_AUTH='user:example-password'
sss new --name another-site
sss sync ./public --project a1b2c3
```

On the server, `SSS_BASIC_AUTH` defines the shared credentials. In the CLI, it supplies credentials for outgoing requests.

`--basic_auth` takes precedence over `SSS_BASIC_AUTH`. If neither is set, the CLI sends no credentials. No login step is required. This flag authenticates the request; it does not change the project's authentication settings.

## Hosting

The server listens on `127.0.0.1:8080` by default. Choose an explicit listen address, persistent data directory, and external URL for deployment:

```sh
sss serve \
  --listen 0.0.0.0 \
  --port 12345 \
  --data-dir /var/lib/sss \
  --public-url https://sss.example
```

Or configure the server through environment variables:

```sh
export SSS_LISTEN=0.0.0.0
export SSS_PORT=12345
export SSS_DATA_DIR=/var/lib/sss
export SSS_PUBLIC_URL=https://sss.example

sss serve
```

You can run sss in a container. A Dockerfile is included in the repository; mount a persistent volume for the data directory.

Projects share a browser origin. Use sss for trusted publishers, not for isolating mutually untrusted tenants.

## Misc

### Update

```sh
sss update
```

Upgrading from 0.7.0 or earlier? Follow the [one-time upgrade instructions](installation.md#updates) if the old updater rejects a release after a Rekor tree change.

Install the latest release and replace registered sss skills with the matching version. Edited skills are backed up first. Use `sss update --check` to check without installing. Restart a running server after updating its binary.

The server checks for the latest stable release at startup and every six hours, then advertises its version on `/api/*` and `/health`. After successful server commands, the CLI reports available CLI or server updates in JSON `info` and on stderr. Notices never update binaries automatically; agents must show the versions and ask the user before running an update. Set `SSS_NO_UPDATE_NOTICE=1` to suppress CLI notices, or use `sss serve --update-check off` / `SSS_UPDATE_CHECK=off` to disable server checks.

For a release mirror or tests, set `SSS_RELEASE_URL`; it defaults to `https://github.com/hmirin/sss/releases/latest`. Plain HTTP is accepted only for loopback hosts.

### Agent Skill

Print the bundled agent skill as Markdown in SKILL.md format:

```sh
sss --skill
```

Give the output to your agent, or save it as `SKILL.md` in your agent's skill directory. It covers project creation, publishing, versions, and optional authentication. The skill is bundled with the binary so its instructions match the installed version; no running server or network access is required.

### Storage

By default, `sss serve` creates `~/.sss` and stores its configuration, project metadata, and version files there. Use `--data-dir` or `SSS_DATA_DIR` to choose another location. Back up the entire data directory to preserve projects and their versions.

The server creates SQLite stores in format 8 and upgrades formats 6 and 7 at startup. The upgrade disables viewer events on existing projects and turns existing comments into threads without an author name. Older servers reject the upgraded store. Back up a stopped server before upgrading if you may need to roll back.

Retained storage quotas default to 10 GiB across the server and 500 MiB per project. Use `sss serve --max-total-storage 10GiB` for the server limit and `sss config --project ID --max-storage 500MiB` for a project's limit. When a publish would exceed either limit, it is rejected without deleting old versions. Quota accounting includes reserves for versions, directories, and files so empty snapshots consume quota. See [CLI storage limits](docs/CLI.md#publish) for details.

## Build and Check

```sh
cargo build --release --locked
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
python3 tests/e2e.py target/release/sss
```

The resulting `target/release/sss` binary contains both the server and CLI. The integration test starts a disposable loopback server and requires Python 3.
