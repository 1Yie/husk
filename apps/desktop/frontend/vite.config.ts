import { openuiIcons } from './openui.config.ts';
import toolCatalog from './tool-catalog.ts';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import path from 'node:path';

export default defineConfig({
	plugins: [react(), openuiIcons()],
	...toolCatalog,
	// Keep the live desktop server's optimized React chunks separate from
	// other Vite entry points that can rebuild dependencies while it runs.
	cacheDir: 'node_modules/.vite-desktop',
	clearScreen: false,
	resolve: {
		dedupe: ['react', 'react-dom'],
		alias: { '@': path.resolve(import.meta.dirname, './src') },
	},
	server: { port: 1420, strictPort: true },
	build: {
		outDir: 'dist',
		target: 'es2021',
		rollupOptions: {
			input: ['index.html', 'core-pilot.html'],
		},
	},
	envPrefix: ['VITE_', 'TAURI_'],
});
