import { defineConfig } from "vite";
import tailwindcss from "@tailwindcss/vite";
import { versionDefine, watchAppVersion } from "./build-version";

export default defineConfig(({ mode }) => ({
  plugins: [tailwindcss(), watchAppVersion()],
  resolve: { alias: { "@": new URL("./src", import.meta.url).pathname.replace(/^\/(.:\/)/, "$1") } },
  define: versionDefine,
  build: {
    rollupOptions: {
      input: mode === "installer-runtime"
        ? { installerRuntime: "installer-runtime.html" }
        : mode === "preview-tools"
          ? { index: "index.html", reminder: "reminder.html", designPack: "design-pack.html", startupPreview: "startup-preview.html", startupGamePreview: "startup-game-preview.html", changelogPreview: "changelog-preview.html", installerPreview: "installer-preview.html" }
          : { index: "index.html", reminder: "reminder.html" },
    },
  },
}));
