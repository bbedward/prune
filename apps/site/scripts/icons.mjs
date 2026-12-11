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

/**
 * The plum, one colour on a 24-wide grid, like wonnet's W and motile's mark: a round body with
 * its seam cut out, and a stem and a leaf above it. `body` is drawn even-odd (the seam is a hole);
 * `top` never touches it, so the two can share a fill.
 */
const MARK = {
  body: "M12 6.1a7.3 8.2 0 1 1 0 16.4a7.3 8.2 0 1 1 0-16.4zM11.55 7.9C9.3 10.1 8.5 14.7 9.5 20C7.3 15.6 8.1 10.4 11.55 7.9z",
  top: "M11.25 5.85L12.2 2.1L13.5 2.42L12.55 5.85zM13.8 3.85C15.15 1.7 17.95 0.75 20.65 1.55C19.35 3.9 16.55 4.8 13.8 3.85z",
}
// Motile's tile: near-black, with the mark in white.
const TILE = "#0a0b0f"
const INK = "#ffffff"

const GRADIENTS = ""

/** The mark's shapes, at 24 units, in `ink`. */
const shapes = (ink) =>
  `<path d="${MARK.body}" fill="${ink}" fill-rule="evenodd"/><path d="${MARK.top}" fill="${ink}"/>`
const markShapes = shapes(INK)

/** The mark centred in a `canvas`-wide square, `ratio` of its width. */
// The mark's own bounds on its 24 grid, so it is placed by what's drawn, not by the empty grid.
const BOX = { x: 4.7, y: 0.75, w: 15.95, h: 21.75 }

function mark(canvas, ratio) {
  const scale = (canvas * ratio) / BOX.h
  const x = (canvas - BOX.w * scale) / 2 - BOX.x * scale
  const y = (canvas - BOX.h * scale) / 2 - BOX.y * scale
  const n = (v) => Number(v.toFixed(3))
  return `<g transform="translate(${n(x)} ${n(y)}) scale(${n(scale)})">${markShapes}</g>`
}

const svg = (canvas, body) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${canvas} ${canvas}">${body}</svg>\n`

/** The mark alone, for the site's header: black, like wonnet's and motile's. */
const bare = () =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${BOX.x} ${BOX.y} ${BOX.w} ${BOX.h}">${shapes("#000")}</svg>\n`

/** A rounded tile, for places that show the icon as it is. */
const tile = (ratio) =>
  svg(
    32,
    `<rect width="32" height="32" rx="8" fill="${TILE}"/>${mark(32, ratio)}`
  )

/** A full square, for places that cut their own shape out of it. */
const square = (ratio) =>
  svg(32, `<rect width="32" height="32" fill="${TILE}"/>${mark(32, ratio)}`)

/** The Mac's icon grid: an 824 tile in 1024, with the system's soft shadow under it. */
const mac = () =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><defs><filter id="shadow" x="-10%" y="-10%" width="120%" height="125%"><feDropShadow dx="0" dy="10" stdDeviation="12" flood-color="#000" flood-opacity="0.28"/></filter></defs><rect x="100" y="100" width="824" height="824" rx="185" fill="${TILE}" filter="url(#shadow)"/><g transform="translate(100 100)">${mark(824, 0.78)}</g></svg>\n`

// How much of a tile's width the mark takes up.
const MARK_IN_TILE = 0.8
const MARK_IN_APPLE_TILE = 680 / 1024

/** Rasterised at twice the size it is asked for, then scaled down. */
function png(source, size) {
  const [, , w, h] = source
    .match(/viewBox="([^"]+)"/)[1]
    .split(/\s+/)
    .map(Number)
  const density = (72 * 2 * size) / Math.max(w, h)
  return sharp(Buffer.from(source), { density })
    .resize(size, size, {
      fit: "contain",
      background: { r: 0, g: 0, b: 0, alpha: 0 },
    })
    .png()
    .toBuffer()
}

const opaque = async (source, size) =>
  sharp(await png(source, size))
    .flatten({ background: TILE })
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
      background_color: "#0a0b0f",
      theme_color: "#0a0b0f",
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
  "apple-touch-icon.png": await opaque(square(0.78), 180),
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
  // The menu bar / tray icon: the bare mark, black on clear (macOS tints it as a template).
  "tray.png": await png(bare(), 44),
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
