// Draws the link preview image, public/preview.png, from the /preview/ page. Run it with
// `pnpm preview-image` after the player mock changes.
import { writeFileSync } from "node:fs"
import { dev } from "astro"
import { chromium } from "playwright"

const server = await dev({
  root: new URL("..", import.meta.url),
  logLevel: "error",
  devToolbar: { enabled: false },
})
const browser = await chromium.launch()
try {
  const page = await browser.newPage({
    viewport: { width: 1200, height: 630 },
    deviceScaleFactor: 2,
    colorScheme: "light",
  })
  await page.goto(`http://localhost:${server.address.port}/preview/`)
  await page.evaluate(() => document.fonts.ready)
  await page.getByText("Good evening").first().waitFor()
  writeFileSync(
    new URL("../public/preview.png", import.meta.url),
    await page.screenshot()
  )
} finally {
  await browser.close()
  await server.stop()
}
