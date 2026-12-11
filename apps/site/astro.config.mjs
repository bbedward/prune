// @ts-check

import { copyFileSync } from "node:fs"
import react from "@astrojs/react"
import tailwindcss from "@tailwindcss/vite"
import { defineConfig } from "astro/config"

/** public/install is the one install script; /linux, /mac and /install.sh are copies of it. */
const installAliases = {
  name: "install-aliases",
  hooks: {
    /** @param {{ dir: URL }} build */
    "astro:build:done": ({ dir }) => {
      for (const alias of ["linux", "mac", "install.sh"])
        copyFileSync(new URL("install", dir), new URL(alias, dir))
    },
  },
}

export default defineConfig({
  site: "https://prune.eat",
  trailingSlash: "always",
  vite: {
    plugins: [tailwindcss()],
  },
  integrations: [react(), installAliases],
})
