import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import { analyticsHeadEntries } from './src/lib/analytics-snippets.mjs';

export default defineConfig({
  site: 'https://kosmokrator.dev',
  trailingSlash: 'always',
  build: {
    concurrency: 1,
  },
  integrations: [
    starlight({
      title: 'KosmoKrator',
      description: 'A coding agent for the terminal, with a sandbox, a swarm of agents, sessions and memory.',
      favicon: '/favicon.svg',
      logo: {
        src: './src/assets/logo.svg',
        replacesTitle: false,
      },
      components: {
        Footer: './src/components/StarlightFooter.astro',
      },
      customCss: ['./src/styles/custom.css'],
      social: [
        { icon: 'github', label: 'GitHub', href: 'https://github.com/OpenCompanyApp/kosmokrator' },
      ],
      lastUpdated: true,
      tableOfContents: {
        minHeadingLevel: 2,
        maxHeadingLevel: 4,
      },
      head: [
        {
          tag: 'script',
          attrs: { 'is:inline': true },
          content:
            "try{if(!localStorage.getItem('starlight-theme'))localStorage.setItem('starlight-theme','dark')}catch(e){}",
        },
        {
          tag: 'meta',
          attrs: {
            property: 'og:image',
            content: 'https://kosmokrator.dev/og.png',
          },
        },
        {
          tag: 'meta',
          attrs: {
            property: 'og:image:width',
            content: '1200',
          },
        },
        {
          tag: 'meta',
          attrs: {
            property: 'og:image:height',
            content: '630',
          },
        },
        {
          tag: 'meta',
          attrs: {
            name: 'twitter:card',
            content: 'summary_large_image',
          },
        },
        {
          tag: 'meta',
          attrs: {
            name: 'twitter:image',
            content: 'https://kosmokrator.dev/og.png',
          },
        },
        ...analyticsHeadEntries,
      ],
      sidebar: [
        {
          label: 'Start',
          items: [
            { slug: 'docs/getting-started' },
            { slug: 'docs/installation' },
            { slug: 'docs/upgrading' },
            { slug: 'docs/configuration' },
            { slug: 'docs/providers' },
            { slug: 'docs/troubleshooting' },
            { slug: 'docs/changelog' },
          ],
        },
        {
          label: 'Use it',
          items: [
            { slug: 'docs/ui-guide' },
            { slug: 'docs/commands' },
            { slug: 'docs/permissions' },
            { slug: 'docs/agents' },
            { slug: 'docs/recipes' },
            { slug: 'docs/sessions-memory' },
          ],
        },
        {
          label: 'Connect and automate',
          items: [
            { slug: 'docs/headless' },
            { slug: 'docs/cli-reference' },
            { slug: 'docs/mcp' },
            { slug: 'docs/acp' },
            { slug: 'docs/web' },
          ],
        },
        {
          label: 'How it works',
          items: [
            { slug: 'docs/architecture' },
            { slug: 'docs/tools' },
            { slug: 'docs/context' },
          ],
        },
      ],
    }),
  ],
});
