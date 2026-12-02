# Public APIs catalog

The [public-apis](https://github.com/public-apis/public-apis) list is a community index of about
2,700 free APIs across 50 categories. Studio keeps a local copy so you can browse it in the app and
agents can search it through `agentos-hub`.

## Where it lives

- **Studio:** Code > **Public APIs**. Search by name or description, filter by category, auth or
  HTTPS only, and press **Refresh from GitHub** to fetch the latest list.
- **Agents:** the hub tool `search_public_apis` takes `query`, `category` and `limit` (default 10,
  clamped to 50) and returns matching entries as JSON.

Both read the same on-disk cache, so a refresh in the app is visible to agents on their next call.

## How the cache works

- The source is the README of `public-apis` on the `master` branch, fetched with a 2 MB cap.
- Parsing understands the category headers (`### Category`) and the table rows
  (`| API | Description | Auth | HTTPS | CORS |`), including escaped pipes in descriptions and rows
  without a web link.
- The parsed catalog is written atomically to `%APPDATA%\agentos-studio\public-apis.json` with its
  fetch time.
- A search never hits the network. When no cache exists the tool returns how to fetch it: open the
  view and press Refresh from GitHub, or call `public_apis_catalog` with `refresh: true`.

## Fields

| Field | Meaning |
|---|---|
| `name`, `description`, `link` | The API and its documentation page |
| `category` | The README section it was listed under |
| `auth` | `No`, `OAuth` or an `apiKey` variant |
| `https` | Whether the documented endpoint supports HTTPS |
| `cors` | `Yes`, `No` or `Unknown`, as listed upstream |

## Using an entry

Each row has a copy-prompt button and an open button, both icon-only with tooltips. The prompt is
a ready-made instruction that names the API, its link, its auth mode and CORS status, so a chat or
mission can pick it up without you retyping the details.

## Notes

- The catalog is a copy, not a live probe. Auth and CORS values are what upstream says, not a test
  result.
- Upstream restructures the README occasionally. The parser skips anything that no longer matches
  the table shape instead of failing the whole fetch, and the tests cover the empty and reformatted
  cases.
- The view renders the first 150 matches per filter; the hub tool returns at most 50.
