import { cpSync, readFileSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { defineConfig } from "vite";
import tailwindcss from "@tailwindcss/vite";
import { versionDefine, watchAppVersion } from "./build-version";

export default defineConfig(({ mode }) => ({
  plugins: [tailwindcss(), watchAppVersion(), {
    name: "iris-release-assets",
    apply: "build",
    writeBundle(options, bundle) {
      if (mode === "preview-tools") return;
      const out = resolve(options.dir!);
      const source = resolve("public");
      if (mode === "installer-runtime") {
        // Installer and uninstaller share the same static artwork references.
        const refs = Object.keys(bundle).filter(file => /\.(js|css|html)$/.test(file))
          .map(file => readFileSync(join(out, file), "utf8")).join("\n");
        for (const file of readdirSync(join(source, "brand"), { recursive: true, encoding: "utf8" })) {
          const key = "brand/" + file.replaceAll("\\", "/");
          if (key.includes(".") && refs.includes("/" + key)) cpSync(join(source, key), join(out, key));
        }
      } else {
        cpSync(source, out, { recursive: true, filter: path => path !== join(source, "brand", "installer") });
      }
    },
  }],
  resolve: { alias: { "@": new URL("./src", import.meta.url).pathname.replace(/^\/(.:\/)/, "$1") } },
  define: versionDefine,
  build: {
    copyPublicDir: mode === "preview-tools",
    rollupOptions: {
      input: mode === "installer-runtime"
        ? { installerRuntime: "installer-runtime.html" }
        : mode === "preview-tools"
          ? { index: "index.html", reminder: "reminder.html", designPack: "design-pack.html", startupPreview: "startup-preview.html", startupGamePreview: "startup-game-preview.html", changelogPreview: "changelog-preview.html", installerPreview: "installer-preview.html" }
          : { index: "index.html", reminder: "reminder.html" },
    },
  },
}));
