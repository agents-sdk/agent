# The user guide

The documentation site for `agent`: from installation to advanced use, built with
[Astro Starlight](https://starlight.astro.build) and deployed to Vercel.

```sh
cd website
npm ci
npm run dev      # http://localhost:4321
npm run build    # static site in dist/
```

- Pages are in `src/content/docs/`, one `.mdx` file per page; the sidebar is in `astro.config.mjs`.
- Complete programs are not written in the pages. They live in `examples/guide/`, are compiled with
  the workspace (`cargo build -p examples --examples`), and pages show them with
  `<Program name="…" />`, which leaves out each file's header. Change the program, and the page
  follows.
- Short fragments are written in the pages; keep them in step with the API.

## Languages

English is at the site root (`src/content/docs/`), Simplified Chinese under `/zh-cn/`
(`src/content/docs/zh-cn/`, the same file names). The language switcher is Starlight's.

- A page changed in English is changed in Chinese in the same pull request. A page missing from
  `zh-cn/` falls back to English with a notice, so a new page can land before its translation.
- Links inside a Chinese page point to Chinese pages (`/zh-cn/...`), and anchors use the Chinese
  headings (`/zh-cn/control/approval/#稍后决定`).
- Code stays as it is; comments in short fragments may be translated, the programs from
  `examples/guide/` are shown unchanged.
- Sidebar labels have a `translations: { 'zh-CN': '…' }` entry in `astro.config.mjs`.

## Brand

The logo is a lowercase `a` whose bowl is a loop arrow running back into the stem: the agent loop.
`src/assets/logo-light.svg` (#F05A23) and `logo-dark.svg` (#F7824F) are the mark beside the title;
`public/favicon.svg` is the white mark on an #F05A23 tile. The accent colors are in
`src/styles/custom.css`.

## Deploying

The Vercel project's **Root Directory** is `website`; `vercel.json` sets the rest. Vercel builds the
whole repository checkout, so the pages can read `examples/guide/`.
