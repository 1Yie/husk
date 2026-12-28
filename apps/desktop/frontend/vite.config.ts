import { toolCatalogDefines } from './tool-catalog.ts';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import path from 'node:path';

export default defineConfig({
	plugins: [react()],
	define: toolCatalogDefines(),
	clearScreen: false,
	resolve: {
		alias: { '@': path.resolve(import.meta.dirname, './src') },
	},
	server: { port: 1420, strictPort: true },
	build: {
		outDir: 'dist',
		target: 'es2021',
		rollupOptions: { input: ['index.html', 'core-pilot.html'] },
	},
	envPrefix: ['VITE_', 'TAURI_'],
});
