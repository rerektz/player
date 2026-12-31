import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';

const host = process.env.TAURI_DEV_HOST;

export default defineConfig({
  base: './',
  build: {
    // shortcut: no sourcemaps in prod — ship minimal internals, re-enable only when profiling
    sourcemap: false,
    // Keep the shared cloud SDK in a stable chunk across UI-only releases.
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [{ name: 'supabase', test: /[\\/]node_modules[\\/]@supabase[\\/]/ }]
        }
      }
    }
  },
  plugins: [tailwindcss(), svelte()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host ? { protocol: 'ws', host, port: 1421 } : undefined,
    watch: {
      ignored: ['**/src-tauri/**', '**/crates/**']
    }
  }
});
