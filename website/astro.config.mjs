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
			logo: {
				light: './src/assets/logo-light.svg',
				dark: './src/assets/logo-dark.svg',
				alt: 'agent',
			},
			// English at the site root, Simplified Chinese under /zh-cn/. A page not yet translated
			// falls back to English, with a notice.
			defaultLocale: 'root',
			locales: {
				root: { label: 'English', lang: 'en' },
				'zh-cn': { label: '简体中文', lang: 'zh-CN' },
			},
			social: [
				{ icon: 'github', label: 'GitHub', href: 'https://github.com/agents-sdk/agent' },
			],
			editLink: { baseUrl: 'https://github.com/agents-sdk/agent/edit/main/website/' },
			lastUpdated: true,
			customCss: ['./src/styles/custom.css'],
			sidebar: [
				{
					label: 'Start here', translations: { 'zh-CN': '开始' },
					items: [
						{ label: 'Introduction', translations: { 'zh-CN': '简介' }, slug: 'start/introduction' },
						{ label: 'Installation', translations: { 'zh-CN': '安装' }, slug: 'start/installation' },
						{ label: 'Your first model call', translations: { 'zh-CN': '第一次调用模型' }, slug: 'start/first-call' },
						{ label: 'Your first agent', translations: { 'zh-CN': '第一个 agent' }, slug: 'start/first-agent' },
					],
				},
				{
					label: 'Model calls', translations: { 'zh-CN': '调用模型' },
					items: [
						{ label: 'Models and providers', translations: { 'zh-CN': '模型与提供方' }, slug: 'models/providers' },
						{ label: 'Prompts and settings', translations: { 'zh-CN': '提示词与参数' }, slug: 'models/prompts' },
						{ label: 'Streaming', translations: { 'zh-CN': '流式输出' }, slug: 'models/streaming' },
						{ label: 'Typed output', translations: { 'zh-CN': '类型化输出' }, slug: 'models/typed-output' },
						{ label: 'Images and documents', translations: { 'zh-CN': '图片与文档' }, slug: 'models/media' },
					],
				},
				{
					label: 'Tools and agents', translations: { 'zh-CN': '工具与 agent' },
					items: [
						{ label: 'Tools', translations: { 'zh-CN': '工具' }, slug: 'agents/tools' },
						{ label: 'Agents and the loop', translations: { 'zh-CN': 'Agent 与循环' }, slug: 'agents/agents' },
						{ label: 'Run events', translations: { 'zh-CN': '运行事件' }, slug: 'agents/events' },
						{ label: 'Conversations and history', translations: { 'zh-CN': '对话与历史' }, slug: 'agents/history' },
					],
				},
				{
					label: 'Controlling a run', translations: { 'zh-CN': '控制运行' },
					items: [
						{ label: 'Approval', translations: { 'zh-CN': '审批' }, slug: 'control/approval' },
						{ label: 'Steering and interrupting', translations: { 'zh-CN': '引导与打断' }, slug: 'control/steering' },
						{ label: 'Run context', translations: { 'zh-CN': '运行上下文' }, slug: 'control/context' },
						{ label: 'Hooks', translations: { 'zh-CN': 'Hooks' }, slug: 'control/hooks' },
						{ label: 'Sub-agents', translations: { 'zh-CN': '子 agent' }, slug: 'control/sub-agents' },
					],
				},
				{
					label: 'Production', translations: { 'zh-CN': '生产环境' },
					items: [
						{ label: 'Errors and failures', translations: { 'zh-CN': '错误与失败' }, slug: 'production/errors' },
						{ label: 'Middleware', translations: { 'zh-CN': '中间件' }, slug: 'production/middleware' },
						{ label: 'Keys and credentials', translations: { 'zh-CN': '密钥与凭据' }, slug: 'production/credentials' },
						{ label: 'Observability', translations: { 'zh-CN': '可观测性' }, slug: 'production/observability' },
						{ label: 'Persistence', translations: { 'zh-CN': '持久化' }, slug: 'production/persistence' },
						{ label: 'Durable runs', translations: { 'zh-CN': '持久运行' }, slug: 'production/durable' },
						{ label: 'Testing', translations: { 'zh-CN': '测试' }, slug: 'production/testing' },
					],
				},
				{
					label: 'Extending', translations: { 'zh-CN': '扩展' },
					items: [
						{ label: 'Custom providers', translations: { 'zh-CN': '自定义提供方' }, slug: 'extending/providers' },
						{ label: 'Provider profiles', translations: { 'zh-CN': '提供方配置' }, slug: 'extending/profiles' },
						{ label: 'Your own message type', translations: { 'zh-CN': '自定义消息类型' }, slug: 'extending/app-message' },
					],
				},
				{
					label: 'Reference', translations: { 'zh-CN': '参考' },
					items: [
						{ label: 'Feature flags', translations: { 'zh-CN': '特性开关' }, slug: 'reference/features' },
						{ label: 'Built-in providers', translations: { 'zh-CN': '内置提供方' }, slug: 'reference/providers' },
						{ label: 'Defaults', translations: { 'zh-CN': '默认值' }, slug: 'reference/defaults' },
						{ label: 'API docs and design', translations: { 'zh-CN': 'API 文档与设计' }, slug: 'reference/links' },
					],
				},
			],
		}),
	],
});
