// SPDX-License-Identifier: Apache-2.0
// The GUI's front end (adr/0003). `npm run build` writes it into the Python
// package, where `netsim gui` serves it; `npm run dev` serves it with hot
// reload and passes /api to a `netsim gui` already running on port 7420.
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react()],
  build: { outDir: "../src/netsim/gui/static", emptyOutDir: true },
  server: {
    proxy: {
      "/api": {
        target: "http://127.0.0.1:7420",
        changeOrigin: true, // netsim refuses another Host...
        headers: { Origin: "http://127.0.0.1:7420" }, // ...and another Origin
      },
    },
  },
  test: { environment: "node" },
});
