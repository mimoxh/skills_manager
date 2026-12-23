import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import packageJson from "./package.json";

export default defineConfig({
  plugins: [react()],
  define: {
    __APP_VERSION__: JSON.stringify(packageJson.version),
  },
  // 不扫描也不监听 Rust 目录：构建过桌面程序后那里有几个 GB，会让开发服务慢几十秒。
  optimizeDeps: { entries: ["index.html"] },
  server: { watch: { ignored: ["**/src-tauri/**"] } },
});
