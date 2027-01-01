# Third-party files

Files here are other projects' code, kept in this repository as they were published so the site loads
nothing for them from another site. Nobody edits them. `SHA256SUMS` holds each file's sha256, and PR CI
checks them with `sha256sum -c SHA256SUMS` in this directory.

## gridstack 14.1.1

The building block of the IDS overview's arrangeable panels (`static/ids_layout.js`). The page asks for
these two files only from 1200 px wide, and only when a controller has a saved layout or presses "Arrange".

| File | Bytes | sha256 | Source |
|---|---|---|---|
| `gridstack-all.js` | 99,019 | `83667b6e2baea97c4cd01f365c5858231192eb1a0ba45ee82af6f11d096aac9f` | `https://cdn.jsdelivr.net/npm/gridstack@14.1.1/dist/gridstack-all.js` |
| `gridstack.min.css` | 6,138 | `74efc82159c5e8d28cb2cebd9f912be9d728bb07fa83896a6b62f4a843207126` | `https://cdn.jsdelivr.net/npm/gridstack@14.1.1/dist/gridstack.min.css` |
| `gridstack.LICENSE` | 1,135 | `699f41ea8adc362300e41bf712a6f10455dab5d0ed365af8f9fa57a3a1a151f6` | `https://cdn.jsdelivr.net/npm/gridstack@14.1.1/LICENSE` |

- Version 14.1.1, published 2026-11-17, MIT licence (`gridstack.LICENSE`, Alain Dumesny, 2019 to 2026), no
  dependencies (`https://registry.npmjs.org/gridstack`).
- Taken 2026-12-20. Each file's size and sha256 equal the decision record's table and jsDelivr's own list
  (`https://data.jsdelivr.com/v1/packages/npm/gridstack@14.1.1?structure=flat`). The licence keeps its
  content; only its name says whose it is.
- Releases: `https://github.com/gridstack/gridstack.js/releases`.

### Updating it

Only by a story: replace the two files and the licence, write the new version, source, date, sizes and
hashes here and into `SHA256SUMS`, read the release notes of every version skipped, and run the IDS layout's
browser checks. Nothing warns of a new release or a security advisory (there is no package file for a
dependency bot to read), so look at the releases page when a layout story is opened.
