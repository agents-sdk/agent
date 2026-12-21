// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import { fileURLToPath } from 'node:url';

// The guide's complete programs live in `examples/guide/` and are compiled by `cargo`; pages import
// them as raw text, so the code on the site is the code that builds.
const repoRoot = fileURLToPath(new URL('..', import.meta.url));

export default defineConfig({
	site: 'https://agent-docs.vercel.app',
	vite: { server: { fs: { allow: [repoRoot] } } },
	integrations: [
		starlight({
			title: 'agent',
			description: 'Build AI agents in Rust: models, tools, agents, and everything around them.',
			social: [
				{ icon: 'github', label: 'GitHub', href: 'https://github.com/agents-sdk/agent' },
			],
			editLink: { baseUrl: 'https://github.com/agents-sdk/agent/edit/main/website/' },
			lastUpdated: true,
			customCss: ['./src/styles/custom.css'],
			sidebar: [
				{
					label: 'Start here',
					items: [
						{ label: 'Introduction', slug: 'start/introduction' },
						{ label: 'Installation', slug: 'start/installation' },
						{ label: 'Your first model call', slug: 'start/first-call' },
						{ label: 'Your first agent', slug: 'start/first-agent' },
					],
				},
				{
					label: 'Model calls',
					items: [
						{ label: 'Models and providers', slug: 'models/providers' },
						{ label: 'Prompts and settings', slug: 'models/prompts' },
						{ label: 'Streaming', slug: 'models/streaming' },
						{ label: 'Typed output', slug: 'models/typed-output' },
						{ label: 'Images and documents', slug: 'models/media' },
					],
				},
				{
					label: 'Tools and agents',
					items: [
						{ label: 'Tools', slug: 'agents/tools' },
						{ label: 'Agents and the loop', slug: 'agents/agents' },
						{ label: 'Run events', slug: 'agents/events' },
						{ label: 'Conversations and history', slug: 'agents/history' },
					],
				},
				{
					label: 'Controlling a run',
					items: [
						{ label: 'Approval', slug: 'control/approval' },
						{ label: 'Steering and interrupting', slug: 'control/steering' },
						{ label: 'Run context', slug: 'control/context' },
						{ label: 'Hooks', slug: 'control/hooks' },
						{ label: 'Sub-agents', slug: 'control/sub-agents' },
					],
				},
				{
					label: 'Production',
					items: [
						{ label: 'Errors and failures', slug: 'production/errors' },
						{ label: 'Middleware', slug: 'production/middleware' },
						{ label: 'Keys and credentials', slug: 'production/credentials' },
						{ label: 'Observability', slug: 'production/observability' },
						{ label: 'Persistence', slug: 'production/persistence' },
						{ label: 'Durable runs', slug: 'production/durable' },
						{ label: 'Testing', slug: 'production/testing' },
					],
				},
				{
					label: 'Extending',
					items: [
						{ label: 'Custom providers', slug: 'extending/providers' },
						{ label: 'Provider profiles', slug: 'extending/profiles' },
						{ label: 'Your own message type', slug: 'extending/app-message' },
					],
				},
				{
					label: 'Reference',
					items: [
						{ label: 'Feature flags', slug: 'reference/features' },
						{ label: 'Built-in providers', slug: 'reference/providers' },
						{ label: 'Defaults', slug: 'reference/defaults' },
						{ label: 'API docs and design', slug: 'reference/links' },
					],
				},
			],
		}),
	],
});
