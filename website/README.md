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

## Deploying

The Vercel project's **Root Directory** is `website`; `vercel.json` sets the rest. Vercel builds the
whole repository checkout, so the pages can read `examples/guide/`.
