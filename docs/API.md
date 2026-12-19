# HTTP API

Requests and responses use JSON. Basic authentication uses the `Authorization` header; rejected requests return 401 with a Basic challenge. No Bearer tokens or API keys are used.

See [Access levels](../README.md#access-levels). Admin includes Server Write, which includes Project Write on every project. Project Write credentials also grant View. For creation and updates, policy fields (`auth.view`, `auth.write`, `expires_in`, `max_storage`, `on_expire`) require Admin. Policies are `inherit`, `none`, or `basic` with `username` and `password`. Passwords and hashes are never returned.

| Method | Path | Body / result | Authentication |
|---|---|---|---|
| GET | `/health` | `status`, `version` | None |
| POST | `/api/projects` | Optional `name`, `auth`, `expires_in`, `max_storage`, `on_expire`, `comments`, `events`; returns `id`, `url`, `expires_in_seconds`, `expires_at`, `max_storage_bytes`, `on_expire`, `comments`, `events` | Server Write (Admin for policy fields) |
| GET | `/api/projects` | `projects` array with `id`, `name`, `version`, `expires_in_seconds`, `expires_at`, `on_expire`, `comments`, `events`; `?closed=true` includes closed and retained expired projects | Server Write |
| POST | `/api/projects/{id}/close` | No body; returns `project`, `state`, `closed_at`, `changed` | Project Write |
| POST | `/api/projects/{id}/resume` | Optional `expires_in`; returns `project`, `state`, `changed`, `url`, `version`, `version_url`, `expires_in_seconds`, `expires_at`, `on_expire`, `comments`, `events` | Project Write (Admin for expires_in) |
| GET | `/api/projects/{id}` | Metadata, current file count/bytes, total storage_bytes, quota_used_bytes, max_storage_bytes, auth modes, `expires_in_seconds`, `expires_at`, `on_expire`, `comments`, `events`, `open_comments` | Project Write |
| GET | `/api/projects/{id}/manifest` | Current metadata and file hashes | Project Write |
| PATCH | `/api/projects/{id}` | Optional `name`, `auth.view`, `auth.write`, `expires_in`, `max_storage`, `on_expire`, `comments`, `events`; returns `expires_in_seconds`, `expires_at`, `max_storage_bytes`, `on_expire`, `comments`, `events` | Project Write (Admin for policy fields) |
| GET | `/api/projects/{id}/events?after=17` | Fetch the next batch of viewer events | Project Write |
| POST | `/s/{id}/versions/{n}/_sss/events` | Submit an answer to a question in this version | View |
| GET | `/api/projects/{id}/comments?status=open\|resolved\|all` | `project`, `current`, `comments_enabled`, `open`, filtered `comments` | Project Write |
| PATCH, DELETE | `/api/projects/{id}/comments/{n}` | Update `status`, `fixed_in`, `body`, with optional `reply` and `author`; or delete the thread | Project Write |
| POST | `/api/projects/{id}/comments/{n}/replies` | Reply with `body` and optional `author` (default `Publisher`); returns the thread | Project Write |
| PATCH, DELETE | `/api/projects/{id}/comments/{n}/replies/{r}` | Edit a reply's `body` with optional `author`, or delete it | Project Write |
| GET | `/api/status` | Server version, authentication_required, default_expires_in_seconds, default_view_auth, quota_used_bytes, max_total_storage_bytes, default_on_expire | Admin |
| GET | `/api/projects/{id}/versions/{n}/files/{path}` | Raw snapshot file bytes for diff | Project Write |
| POST | `/api/projects/{id}/versions` | Publish a snapshot; returns `expires_at` and `open_comments`; see below | Project Write |
| GET | `/api/projects/{id}/versions` | `project`, `current`, `versions` (integers) | Project Write |
| PUT | `/api/projects/{id}/current` | `version`, `base_revision`; returns `expires_in_seconds`, `expires_at`, `on_expire` | Project Write |
| DELETE | `/api/projects/{id}/versions/{n}` | Delete a non-current version | Admin |
| DELETE | `/api/projects/{id}` | Delete project and all snapshots | Admin |
| GET | `/s/{id}/_sss/comments.js` | Injected comment UI script | View |
| GET, POST | `/s/{id}/_sss/comments` | List all comments; create a comment | View |
| PATCH, DELETE | `/s/{id}/_sss/comments/{n}` | Update or delete a thread | View |
| POST | `/s/{id}/_sss/comments/{n}/replies` | Reply to a thread | View |
| PATCH, DELETE | `/s/{id}/_sss/comments/{n}/replies/{r}` | Edit or delete a reply | View |

## Version Headers and Update Status

Responses from `/api/*` and `/health` include `X-SSS-Version`. When the server has a successful stable-release check result, they also include `X-SSS-Latest-Version` and `X-SSS-Latest-Checked-At`; the latter is the check time as Unix seconds. The two release-check headers are sent together. These headers are not added to `/s/...` responses. `GET /api/status` adds:

```json
{"update":{"server_version":"0.3.0","latest_version":"0.4.0","checked_at":1796428800}}
```

`checked_at` is the Unix-second time of the last successful check. `latest_version` and `checked_at` are `null` until a check succeeds, and remain at the last successful result when a later check fails. With server update checking disabled, both are `null`.

The server checks at startup and every six hours in the background. `--update-check on|off` or `SSS_UPDATE_CHECK` controls it; the default is `on`. When disabled, neither release-check header is sent.

A new project has no published version (`current` / `version` is 0). Its site returns 404 until first publication.

## Publish a Snapshot

Read the manifest to obtain its `revision` concurrency token and `files` mapping from relative paths to SHA-256 hashes. Post:

```json
{
  "mode": "upload",
  "base_revision": "revision-from-manifest",
  "files": {"index.html": "aGVsbG8="}
}
```

File values are base64-encoded bytes. `upload` preserves existing files. `sync` also requires `keep`, an array naming the entire desired file set, and removes other files. `delete` accepts a `delete` array and no uploaded files or keep list. Snapshot publication returns `project`, `revision`, `version`, `version_url`, `url`, file count, byte count, and `expires_at`.

A stale revision returns 409. Rollback also changes this token. Validate the whole update before publishing; rejected uploads never alter the active snapshot. The CLI skips no-op uploads; a direct successful publication request creates a version.

Quota defaults are 500 MiB per project and 10 GiB across the server. The server checks both limits before creating each new snapshot, including direct API requests that copy unchanged files. Exceeding a limit returns 507 without changing the project. Delete old versions to free space; snapshots are never deleted automatically to admit a publish. Quota usage reserves 4 KiB per project for metadata, 64 KiB per version, 4 KiB per directory, and 4 KiB per file plus its content rounded up to 4 KiB. `storage_bytes` reports file payload separately. Other files in the data directory are not charged. Expired retained projects remain charged, including metadata and version reserves, after restart. Successful delete cleanup releases their charges.

## Static Content

`/s/{id}/` serves the current snapshot; `/s/{id}/versions/{n}/` serves a retained snapshot. Trailing-slash paths resolve to `index.html`. Version numbers are canonical integers without leading zeros. The top-level `versions/` and `_sss/` namespaces cannot be uploaded.

All snapshots use current project viewing authentication, including missing asset requests. Responses include guessed MIME types, `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, a no-referrer policy, and a CSP disabling workers and cross-origin framing. Projects share an origin.

When a project's `comments` setting is true, HTML responses receive a script tag at the end of the response. The stored snapshot is unchanged. Non-HTML responses are unchanged. The injected script and viewer endpoints are disabled when `comments` is false; disabled viewer endpoints return 404. The `comments` setting defaults to false. POST accepts `comments: true|false`; PATCH accepts the field with the same boolean values and requires Project Write.

### Comments

Each comment is a thread: the first comment, then its replies and its resolve and re-open history.

Viewer endpoints use the same viewing authentication and expiration gate as static files. The comments script and viewer APIs also require comments to be enabled. There are no viewer accounts: `author` is a self-declared name, and anyone who can view may reply, edit, resolve, re-open, or delete any entry. Viewer writes that create or change an entry must name an `author`; publisher writes default to `Publisher`. Edits record the editor's name in `edited_by`.

Viewer GET returns all threads in number order. POST creates an open thread and returns 201. Its JSON body has `version`, `path`, `selector`, `element_text`, `element_html`, `selected_text`, `viewport: {"width":390,"height":844}`, `author`, and `body`. `version` must exist; `path` must be a valid publish path. Character limits are selector 1–1000, element_text 0–500, element_html 0–2000, selected_text null or 1–1000, author 1–60 after collapsing whitespace, and trimmed body 1–4000. Viewport width and height must each be integers from 1 to 100000. Unknown fields and invalid values return 400.

Every write returns the whole thread:

```json
{"number":1,"version":2,"path":"index.html","selector":"main > h1:nth-of-type(1)","element_text":"Title","element_html":"<h1>Title</h1>","selected_text":null,"viewport":{"width":390,"height":844},"author":{"name":"Ada","publisher":false},"body":"Please adjust this title.","status":"resolved","fixed_in":3,"created_at":1764460800,"updated_at":1764464400,"edited_at":null,"edited_by":null,
 "replies":[{"id":1,"kind":"reply","author":{"name":"Publisher","publisher":true},"body":"Shortened in v3.","fixed_in":null,"created_at":1764462000,"edited_at":null,"edited_by":null},
            {"id":2,"kind":"resolved","author":{"name":"Ada","publisher":false},"body":"","fixed_in":3,"created_at":1764464400,"edited_at":null,"edited_by":null}]}
```

Timestamps are Unix seconds. `updated_at` is the last activity in the thread. `edited_at` and `edited_by` record the latest body edit. Threads created before format 8 have an empty author name. Thread numbers increase for the lifetime of the project and are not reused after deletion. Comments do not count against storage quotas. Each project can hold at most 1000 threads and 5000 replies, and each thread at most 200 replies; past these limits creation returns 507. Deleting a thread deletes its replies, and deleting a project deletes its comments.

Publisher listing requires project editing access and works whether comments are enabled or not. The status filter defaults to `open`; accepted values are `open`, `resolved`, and `all`. The response's `open` field always counts every open thread, regardless of the filter.

PATCH on a thread accepts at least one of `status` (`open` or `resolved`), `fixed_in` (an existing version number or null), and `body` (trimmed, 1–4000 characters). `fixed_in` must be null unless the resulting status is resolved. Opening a thread clears `fixed_in`; resolving without a supplied version stores null. A status change appends a `resolved` or `reopened` entry by `author`, which viewers must send. The optional `reply` (0–4000 characters) becomes that entry's text, and is rejected without a status change. Reply POST takes `body` (1–4000) and `author`; replies of kind `reply` need a nonempty body on edit, status entries may be empty. Entry ids count up within a thread. DELETE returns `{"deleted":true,"number":1}`, or with `"reply":2` for a reply. An unknown number returns 404.

Viewer POST, PATCH, and DELETE, including reply routes, reject a present `Sec-Fetch-Site` other than `same-origin`, or a present `Origin` whose host and port differ from `Host`, with 403. These requests require `application/json`.

On project creation, an omitted `auth.view` uses the server's `default_view_auth` setting (`inherit` unless configured as `none`). This also applies when `auth` contains only `write`. An explicit viewing rule always wins, including `inherit`. An omitted `auth.write` remains `inherit`. The resolved rules are stored with the project; server default changes never reinterpret existing rules. PATCH continues to preserve omitted rules.

## Viewer events

Create or configure a project with the boolean `events` setting (default false). Include a UTF-8 `sss-events.json` at the root of the published snapshot:

```json
{
  "questions": {
    "palette": {"choices": ["indigo", "pine"]},
    "lines": {"min": 8, "max": 48}
  }
}
```

HTML served with events enabled includes `<meta name="sss-events-url" content="/s/{id}/versions/{n}/_sss/events">`. Use this URL for both current and fixed-version pages. The endpoint authorizes viewing access and validates the answer against that exact snapshot. Send `Content-Type: application/json` with `{"question":"palette","value":"indigo","client_id":"click-123"}`. Use one client ID per intended submission. A retry of the same answer for that question, project and version returns the same success (204). Reusing the ID with a different answer returns 409.

Requests are limited to 4 KiB and manifests to 64 KiB. Each question declares either a nonempty list of scalar choices or an inclusive finite numeric range. The server accepts at most 60 new answers per rolling minute and 1,000 stored answers per project, and 100,000 stored answers across the server. Duplicate retries do not consume another slot.

Fetch `/api/projects/{id}/events?after=17` with editing access. The server always responds immediately. It returns up to 100 events in increasing ID order. Example:

```json
{"events":[{"id":18,"version":3,"question":"palette","value":"indigo"}],"next":18}
```

The cursor is exclusive and project-specific. An empty batch echoes the requested cursor in `next`. Treat viewer submissions as input from a holder of viewing access; the endpoint provides no individual identity or proof of a human click. All projects on one host use the same browser origin. Posting and reading both require an open, unexpired project with events enabled. Neither operation extends its lifetime. Disabling events suspends access. Events belong to the project: deleting an old snapshot leaves its collected answers available to the publisher, and deleting the project removes all its answers. The event count limits are separate from file storage quotas.

## Expiration and Settings

`expires_in` is a positive integer followed by `s`, `m`, `h`, `d`, or `w`, or the string `none`. Omission on POST inherits the configured server default; omission on PATCH preserves the current lifetime and deadline. The deadline is the lifetime after the latest successful publish, rollback, or resume. Setting `expires_in` restarts it; `none` removes expiration. Name or authentication changes, reads, and deleting an old version do not renew it. Responses expose `expires_in_seconds` as an integer or null and `expires_at` as Unix seconds or null. Server defaults apply only on creation. Existing projects without a deadline remain unlimited.

PATCH validates and applies name, authentication, expiration, `max_storage`, and `on_expire` together. For example: `{"auth":{"view":{"mode":"none"}},"expires_in":"7d","max_storage":"500MiB"}`. `max_storage` accepts a positive whole number followed by `B`, `KiB`, `MiB`, or `GiB`; omission preserves the current limit. A lower limit can be set below existing usage without deleting data, but further publication then fails until usage falls. Server operators set the global limit with `--max-total-storage` or `SSS_MAX_TOTAL_STORAGE` and restart the server. Project writers can change name, comments and events. Authentication summaries expose configured modes, effective authentication_required, and a custom username only; never passwords or hashes.

`on_expire` accepts the strings `delete` and `retain`. POST omission or `null` inherits the server's `default_on_expire`, whose product default is `delete`. PATCH omission or `null` preserves the stored policy. The policy exists even without a lifetime. Disabling and re-enabling expiration preserves it. Changing only `on_expire` preserves the exact deadline. Unknown values and wrong types are rejected without changing any project or files.

Closed and expired projects return 404 for content, images, fixed version URLs, raw snapshot files, comment viewer routes, and individual version deletion. Shared administrator credentials do not bypass these gates. Unauthorized administration requests still require authentication. The deadline gate applies before cleanup. The default project list excludes both states. `GET /api/projects?closed=true` lists closed projects and expired projects with `on_expire=retain`; each entry includes `state` (`closed` or `expired`), `closed_at`, and the usual version and expiration metadata. Expired projects with `on_expire=delete` are omitted.

`POST /api/projects/{id}/close` requires Project Write. An open, unexpired project is closed and gets a Unix `closed_at` timestamp. Repeating the request returns `changed: false` and preserves that timestamp. Expired or missing projects return 404. Closing does not change expiration or cleanup policy.

`POST /api/projects/{id}/resume` accepts no body or `{"expires_in":"30d"}` / `{"expires_in":"none"}`; unknown fields are rejected. It requires Project Write, or Admin when supplying `expires_in`. Resuming a closed project or an expired retained project clears `closed_at`; if a lifetime remains, its deadline is reset from the current time. A supplied `expires_in` replaces the lifetime, and `none` removes it. Resuming an open, unexpired project makes no changes, even when `expires_in` is supplied. Expired projects with `on_expire=delete` return 409 and cannot be resumed; projects already removed by cleanup return 404. Resume preserves the URL, selected version, content, authentication, comments, and `on_expire`, and does not create a version.

Admin can permanently delete a closed or retained expired project without resuming it using `DELETE /api/projects/{id}`. Without a configured Admin, the project write rule still applies. Expired projects with `on_expire=delete` return 404 and are removed by cleanup.

Cleanup runs on startup and every 30 seconds. With `on_expire=delete`, it removes all files, versions, and metadata; failed deletions are retried. With `on_expire=retain`, it leaves stored bytes, rows, and the exact deadline unchanged until a resume resets the deadline. The closed state does not alter cleanup behavior.
