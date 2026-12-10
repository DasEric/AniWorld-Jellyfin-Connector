# AniWorld Requests for Fliks

> [!IMPORTANT]
> **Jellyfin support ended with version 2.3.1.** Up to and including [v2.3.1](https://github.com/DasEric/AniWorld-Jellyfin-Connector/releases/tag/v2.3.1), this connector was a Jellyfin plugin. That Jellyfin support no longer exists, because the project has moved from Jellyfin to [Fliks](https://github.com/fliks-app/fliks). From 3.0.0 on, the connector is a Fliks plugin. If you still run Jellyfin, stay on v2.3.1; it will not receive further updates.

Request films and series from your [H0melab Downloader](https://github.com/DasEric/H0melab-Downloader-V2) directly in Fliks. The request page shows only what the downloader can actually deliver, and the user chooses the audio language (dub or sub), German subtitles where offered, and the hoster.

Fliks' own **Requests** entry opens this request page instead of the Fliks one, and Fliks' own request buttons are hidden. Everything else in Fliks stays as it is.

## Requirements

- **Fliks 7.6** or newer 7.x, run with Docker (the official `ghcr.io/fliks-app/fliks` image).
- [H0melab Downloader](https://github.com/DasEric/H0melab-Downloader-V2) **2.5.0 or newer**, with central movie and series destinations configured.
- A downloader API key with **administrator / full access**.
- The Fliks server must reach the downloader over the network, and the downloader's movie and series folders must be Fliks libraries.

## How it fits together

| Part | What it does |
| --- | --- |
| `plugin/` | The Fliks plugin `aniworld.requests` (Rust, WebAssembly). It talks to the downloader, keeps requests, owners and deletions in its own database schema, and serves the request page. |
| `docker/aniworld-entrypoint.sh` | Starts Fliks from a copy of its web client into which `aniworld-loader.js` is inserted, then runs Fliks' normal start command. |
| `docker/aniworld-loader.js` | Shows the plugin's page on `/requests` in place of Fliks' page and hides Fliks' other request buttons. |

Fliks plugins cannot add their own pages to the Fliks web app, so the loader is the way the request page gets in. The Fliks image itself is not modified: without the entrypoint override, Fliks starts unchanged.

The H0melab Downloader downloads and stores the files in the movie and series folders; Fliks picks them up through its library watch.

## Installation

### 1. Install the plugin

1. Download `aniworld.requests-<version>.fkplugin` and `aniworld-docker-<version>.zip` from the [latest release](https://github.com/DasEric/AniWorld-Jellyfin-Connector/releases/latest).
2. In Fliks, open **Settings → Plugins** and switch on **Allow unsigned plugins** (the plugin is not signed by the Fliks catalog).
3. Upload the `.fkplugin` file and confirm the install. Fliks asks for access to the **local network**: this is needed to reach the downloader.

### 2. Start Fliks with the request page

1. Unpack `aniworld-docker-<version>.zip` into a folder `aniworld` next to your Fliks `docker-compose.yml`.
2. Copy `aniworld/docker-compose.override.example.yml` to `docker-compose.override.yml` next to it (or merge its `fliks` part into your compose file).
3. Run `docker compose up -d`. The Fliks log shows `[aniworld] request page loader installed`.

To go back to the original Fliks page, remove the override and recreate the container.

### 3. Connect the downloader

1. In H0melab Downloader, create an **administrator / full-access API key** under **Settings → API keys**.
2. In H0melab Downloader, set the central **movie and show destinations** under **Settings → Custom Paths**. Requests are refused until both exist.
3. In Fliks, add the same folders as a **Movies** library and a **Shows** library (as Fliks sees them inside its container) and keep the library watch on.
4. In Fliks, open **Settings → Plugins → AniWorld Requests**, enter the downloader address as Fliks reaches it (for example `http://192.168.1.10:8080`) and the API key, and save.
5. Open **Requests** in Fliks. As an admin, use **Admin → Verbindung testen** to check the connection.

## Requesting

Open **Requests** in Fliks (in the browser or the installed web app on a phone). Search, or pick a title from a source's recommendations.

- Only sources enabled in the downloader and allowed in the plugin settings are searched.
- The detail dialog checks the title at the source and in your Fliks library. Per language it shows how many episodes the source confirms, how many are already in Fliks, and how many will be requested.
- **Dub** means audio and **Sub** means subtitles; they are not interchangeable. An existing English file does not satisfy a German request. A multi-audio file can satisfy both.
- SerienStream series and ZDF can add **German subtitles** as a selectable track.
- A series request covers all available seasons and only the missing episodes in the chosen language; new episodes are picked up when the request is prepared.
- Requests either start right away or wait for an admin, depending on **Download requests directly** in the plugin settings.

**My requests** shows each request with its download progress. **My media** lists the files your requests created; you can delete them after a preview. Files that already existed, files of other users and files changed since the download stay untouched.

The Fliks Android app from the Play Store does not use the web client, so it still shows Fliks' own request page. Use Fliks in the browser or as an installed web app.

## Settings

| Setting | Meaning |
| --- | --- |
| Downloader address / API key | Connection to the H0melab Downloader. |
| Download requests directly | Off: each request waits for an admin's approval. |
| Maintenance mode / message | Stops new requests and hand-overs; the page shows the message. |
| Default language / hoster | Preselected in the request dialog. |
| Allowed sources | Comma-separated source ids, for example `aniworld,sto`. Empty means every source enabled in the downloader. |
| Open requests per user | Limit for unfinished requests. |
| Sources searched at once | Parallel searches per query. |

## Troubleshooting

| Problem | Check |
| --- | --- |
| Fliks shows its own request page | The override is not active: check the `[aniworld]` line in the Fliks log, the mounted `aniworld` folder and the entrypoint. Reload the browser. |
| "Plugin is not installed or not enabled" | Install the `.fkplugin`, and check **Settings → Plugins** for a failed status. |
| Connection or source-list error | Downloader address (as reached from the Fliks container), local network access granted at install, and a full-access API key. |
| File-receipt / protocol error | Update the downloader to 2.5.0 or newer. |
| Download finished but missing in Fliks | The movie/show folders must be Fliks libraries with the library watch on, at the paths Fliks sees. |
| A language is only partly available | Unconfirmed episodes stay open; the rest is downloaded in the chosen language. |

## Development

```powershell
cargo test -p aniworld-requests
```

```powershell
node --test plugin/web/tests/search-results.test.cjs plugin/web/tests/submit-request.test.cjs
```

`scripts/build.ps1` runs the tests and packages the plugin with `cargo xtask package plugin`. The Fliks packager needs Linux or macOS; on Windows use WSL, or push a `v*` tag and let the release workflow build it. `scripts/set-version.ps1 -Version x.y.z` updates every version string.

## License

[MIT](LICENSE). Copyright © 2026 Eric / @DasEric. See [NOTICE](NOTICE) for acknowledgements.
