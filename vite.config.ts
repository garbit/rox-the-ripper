import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
// @ts-expect-error no @types/node: only this one value is read
import process from "node:process";

const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(() => ({
  plugins: [react()],
  // Keep Rust compiler errors on screen during `tauri dev`.
  clearScreen: false,
  server: {
    // Tauri expects this exact port.
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host ? { protocol: "ws", host, port: 1421 } : undefined,
    watch: { ignored: ["**/src-tauri/**", "**/crates/**", "**/target/**"] },
  },
  build: {
    // The app only ever runs in the system webviews Tauri 2 supports.
    target: ["es2022", "safari15", "chrome110"],
  },
}));
