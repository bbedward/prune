// Draws every icon from the mark: the site's favicons, touch and home-screen icons and its
// manifest, and the app's icons in app/assets (icon.svg, icon.png, prune.png, prune.ico, and
// Prune.icns on a Mac, which has iconutil). Run it with `pnpm icons`.
import { execFileSync } from "node:child_process"
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import sharp from "sharp"

const ASSETS = new URL("../../../app/assets/", import.meta.url)
const PUBLIC = new URL("../public/", import.meta.url)

/** The plum, on a 24-wide grid: a round body with its seam, a stem and a leaf. */
const MARK = {
  body: "M12 6.5a8 8 0 1 1 0 16a8 8 0 1 1 0-16zM11.75 8.1A9.5 9.5 0 0 0 8.2 20.4A14 14 0 0 1 11.75 8.1z",
  stem: "M11.85 7.3L12.75 3.1",
  leaf: "M13.1 4.25A5 5 0 0 1 19.6 2.3A5 5 0 0 1 13.1 4.25z",
}
const PURPLE_TOP = "#8a4cc4"
const PURPLE_BOTTOM = "#3f1566"
const LEAF_TOP = "#7cc36a"
const LEAF_BOTTOM = "#3f8f4a"
const STEM = "#4a2e1c"
// The tile under the mark, light as the site's background, with a lilac tint.
const TILE_TOP = "#fdfbff"
const TILE_BOTTOM = "#ece2f7"

const GRADIENTS = `<linearGradient id="body" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="${PURPLE_TOP}"/><stop offset="1" stop-color="${PURPLE_BOTTOM}"/></linearGradient><linearGradient id="leaf" x1="0" y1="1" x2="1" y2="0"><stop offset="0" stop-color="${LEAF_TOP}"/><stop offset="1" stop-color="${LEAF_BOTTOM}"/></linearGradient><linearGradient id="tile" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${TILE_TOP}"/><stop offset="1" stop-color="${TILE_BOTTOM}"/></linearGradient>`

/** The mark's shapes, at 24 units. */
const markShapes = `<path d="${MARK.stem}" stroke="${STEM}" stroke-width="1.3" stroke-linecap="round" fill="none"/><path d="${MARK.leaf}" fill="url(#leaf)"/><path d="${MARK.body}" fill="url(#body)" fill-rule="evenodd"/>`

/** The mark centred in a `canvas`-wide square, `ratio` of its width. */
function mark(canvas, ratio) {
  const size = canvas * ratio
  const offset = Number(((canvas - size) / 2).toFixed(2))
  return `<g transform="translate(${offset} ${offset}) scale(${Number((size / 24).toFixed(4))})">${markShapes}</g>`
}

const svg = (canvas, body) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${canvas} ${canvas}"><defs>${GRADIENTS}</defs>${body}</svg>\n`

/** The mark alone, for the site's header. */
const bare = () => svg(24, markShapes)

/** A rounded tile, for places that show the icon as it is. */
const tile = (ratio) =>
  svg(
    32,
    `<rect width="32" height="32" rx="7.2" fill="url(#tile)"/>${mark(32, ratio)}`
  )

/** A full square, for places that cut their own shape out of it. */
const square = (ratio) =>
  svg(32, `<rect width="32" height="32" fill="url(#tile)"/>${mark(32, ratio)}`)

/** The Mac's icon grid: an 824 tile in 1024, with the system's soft shadow under it. */
const mac = () =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><defs>${GRADIENTS}<filter id="shadow" x="-10%" y="-10%" width="120%" height="125%"><feDropShadow dx="0" dy="10" stdDeviation="12" flood-color="#000" flood-opacity="0.28"/></filter></defs><rect x="100" y="100" width="824" height="824" rx="185" fill="url(#tile)" filter="url(#shadow)"/><g transform="translate(100 100)">${mark(824, 0.66)}</g></svg>\n`

// How much of a tile's width the mark takes up.
const MARK_IN_TILE = 24 / 32
const MARK_IN_APPLE_TILE = 680 / 1024

/** Rasterised at twice the size it is asked for, then scaled down. */
function png(source, size) {
  const canvas = Number(source.match(/viewBox="0 0 (\d+)/)[1])
  const density = (72 * 2 * size) / canvas
  return sharp(Buffer.from(source), { density })
    .resize(size, size)
    .png()
    .toBuffer()
}

const opaque = async (source, size) =>
  sharp(await png(source, size))
    .flatten({ background: TILE_TOP })
    .png()
    .toBuffer()

/** An .ico file holding the PNGs as they are. */
function ico(images) {
  const header = Buffer.alloc(6)
  header.writeUInt16LE(1, 2)
  header.writeUInt16LE(images.length, 4)
  let offset = header.length + 16 * images.length
  const entries = images.map(({ size, data }) => {
    const entry = Buffer.alloc(16)
    entry.writeUInt8(size >= 256 ? 0 : size, 0)
    entry.writeUInt8(size >= 256 ? 0 : size, 1)
    entry.writeUInt16LE(1, 4)
    entry.writeUInt16LE(32, 6)
    entry.writeUInt32LE(data.length, 8)
    entry.writeUInt32LE(offset, 12)
    offset += data.length
    return entry
  })
  return Buffer.concat([
    header,
    ...entries,
    ...images.map((image) => image.data),
  ])
}

const icoOf = async (source, sizes) =>
  ico(
    await Promise.all(
      sizes.map(async (size) => ({ size, data: await png(source, size) }))
    )
  )

/** What a phone shows while the site opens from its home screen. */
function manifest() {
  const icon = (name, size, purpose) => ({
    src: `/${name}`,
    sizes: `${size}x${size}`,
    type: "image/png",
    ...(purpose && { purpose }),
  })
  return `${JSON.stringify(
    {
      name: "Prune",
      short_name: "Prune",
      description: "YouTube Music as a real app",
      start_url: "/",
      display: "standalone",
      background_color: "#ffffff",
      theme_color: "#ffffff",
      icons: [
        icon("icon-192.png", 192),
        icon("icon-512.png", 512),
        icon("icon-maskable-512.png", 512, "maskable"),
      ],
    },
    null,
    2
  )}\n`
}

const site = {
  "logo.svg": bare(),
  "favicon.svg": tile(MARK_IN_TILE),
  "favicon.ico": await icoOf(tile(MARK_IN_TILE), [16, 32, 48]),
  "apple-touch-icon.png": await opaque(square(MARK_IN_APPLE_TILE), 180),
  "icon-192.png": await png(tile(MARK_IN_TILE), 192),
  "icon-512.png": await png(tile(MARK_IN_TILE), 512),
  // A launcher may crop this one to a circle 80% of its width.
  "icon-maskable-512.png": await opaque(square(0.54), 512),
  "site.webmanifest": manifest(),
}
for (const [name, data] of Object.entries(site))
  writeFileSync(new URL(name, PUBLIC), data)

const app = {
  "icon.svg": tile(MARK_IN_TILE),
  "icon.png": await png(tile(MARK_IN_TILE), 1024),
  // The AppImage's and the Linux desktop's icon.
  "prune.png": await png(tile(MARK_IN_TILE), 256),
  "prune.ico": await icoOf(tile(MARK_IN_TILE), [16, 24, 32, 48, 64, 128, 256]),
}
mkdirSync(ASSETS, { recursive: true })
for (const [name, data] of Object.entries(app))
  writeFileSync(new URL(name, ASSETS), data)

if (process.platform === "darwin") {
  const work = mkdtempSync(join(tmpdir(), "prune-icons-"))
  const iconset = join(work, "Prune.iconset")
  mkdirSync(iconset)
  for (const size of [16, 32, 128, 256, 512]) {
    writeFileSync(
      join(iconset, `icon_${size}x${size}.png`),
      await png(mac(), size)
    )
    writeFileSync(
      join(iconset, `icon_${size}x${size}@2x.png`),
      await png(mac(), size * 2)
    )
  }
  execFileSync("iconutil", [
    "-c",
    "icns",
    iconset,
    "-o",
    new URL("Prune.icns", ASSETS).pathname,
  ])
  rmSync(work, { recursive: true })
} else {
  console.warn(
    "Prune.icns is made with iconutil, on a Mac; it was left as it is."
  )
}
