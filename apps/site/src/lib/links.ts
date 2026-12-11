export const GITHUB_URL = "https://github.com/bbedward/prune"
export const ISSUES_URL = `${GITHUB_URL}/issues`
export const LICENSE_URL = `${GITHUB_URL}/blob/main/LICENSE`
export const PEAR_URL = "https://github.com/pear-devs/pear-desktop"
export const TAGLINE = "YouTube Music as a real app"
export const DESCRIPTION =
  "A native YouTube Music player for macOS, Windows and Linux. Fast, light, no browser inside, and every Pear plugin you liked built in."

const LATEST_RELEASE = `${GITHUB_URL}/releases/latest/download`

/** A system Prune is built for. */
export type Platform = "macos" | "windows" | "linux" | "android"

/** The one-line installers, which find the right download themselves. Android has none: its
 * APK is the download. */
export const INSTALL_SH = "curl -fsSL https://prune.eat/install | sh"
export const INSTALL_PS1 = "irm https://prune.eat/install.ps1 | iex"

export const PLATFORMS: {
  platform: Platform
  name: string
  command?: string
}[] = [
  { platform: "macos", name: "macOS", command: INSTALL_SH },
  { platform: "windows", name: "Windows", command: INSTALL_PS1 },
  { platform: "linux", name: "Linux", command: INSTALL_SH },
  { platform: "android", name: "Android" },
]

/** The iPhone app, unsigned, to sideload with AltStore or SideStore (they sign it with the
 * reader's own Apple ID). */
export const IPA_URL = `${LATEST_RELEASE}/Prune.ipa`
export const ALTSTORE_URL = "https://altstore.io"
export const SIDESTORE_URL = "https://sidestore.io"

export type Download = {
  platform: Platform
  /** The processor it is built for. */
  arch: "x86_64" | "arm64"
  title: string
  detail: string
  url: string
}

/** Every file a release carries; the first of a system is the one it is offered. The names never
 * change: installed copies update themselves from them. */
export const DOWNLOADS: Download[] = [
  {
    platform: "macos",
    arch: "arm64",
    title: "Apple silicon",
    detail: "M1 or later, macOS 13 or later",
    url: `${LATEST_RELEASE}/Prune-macos-arm64.zip`,
  },
  {
    platform: "macos",
    arch: "x86_64",
    title: "Intel",
    detail: "Macs with an Intel processor",
    url: `${LATEST_RELEASE}/Prune-macos-x86_64.zip`,
  },
  {
    platform: "windows",
    arch: "x86_64",
    title: "Intel and AMD",
    detail: "Windows 10 or later, portable zip",
    url: `${LATEST_RELEASE}/Prune-windows-x86_64.zip`,
  },
  {
    platform: "linux",
    arch: "x86_64",
    title: "Intel and AMD",
    detail: "AppImage, for any distribution",
    url: `${LATEST_RELEASE}/Prune-linux-x86_64.AppImage`,
  },
  {
    platform: "linux",
    arch: "arm64",
    title: "ARM",
    detail: "AppImage, for aarch64 machines",
    url: `${LATEST_RELEASE}/Prune-linux-aarch64.AppImage`,
  },
  {
    platform: "android",
    arch: "arm64",
    title: "APK",
    detail: "Android 10 or later, updates itself",
    url: `${LATEST_RELEASE}/Prune.apk`,
  },
]
