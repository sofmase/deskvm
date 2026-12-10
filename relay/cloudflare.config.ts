import { bindings, defineConfig, exports } from "cf/config";

export default defineConfig({
  worker: {
    name: "craterline-relay",
    entrypoint: "./src/index.js",
    compatibilityDate: "2025-11-01",
    workersDev: true,
    previewUrls: false,
    env: {
      GAMES: bindings.durableObject({ worker: "craterline-relay", exportName: "Game" }),
    },
    exports: {
      Game: exports.durableObject({ storage: "sqlite" }),
    },
  },
});
