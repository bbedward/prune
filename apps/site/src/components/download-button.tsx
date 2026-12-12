import {
  Fragment,
  type ReactNode,
  useRef,
  useState,
  useSyncExternalStore,
} from "react"
import { CheckIcon, ChevronDownIcon, CopyIcon } from "lucide-react"
import { OSIcon } from "@/components/os-icon"
import { buttonVariants } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import {
  ALTSTORE_URL,
  DOWNLOADS,
  IPA_URL,
  PLATFORMS,
  SIDESTORE_URL,
  type Download,
} from "@/lib/links"
import { cn } from "@/lib/utils"

/** The download for the system the page is read on, as far as the browser says. A Mac's browser
 * doesn't say which processor it has, so Macs are offered Apple silicon. */
function offered(): Download {
  const agent = navigator.userAgent
  const platform = navigator.platform
  const arm = /aarch64|arm64|armv8/i.test(`${agent} ${platform}`)
  const of = (system: Download["platform"]) =>
    DOWNLOADS.find(
      (download) =>
        download.platform === system && (download.arch === "arm64") === arm
    ) ?? DOWNLOADS.find((download) => download.platform === system)
  if (/Android/.test(agent)) return of("android") ?? DOWNLOADS[0]
  if (/Win/.test(platform)) return of("windows") ?? DOWNLOADS[0]
  if (/Linux/.test(platform) && !/Android/.test(agent))
    return of("linux") ?? DOWNLOADS[0]
  return DOWNLOADS[0]
}

/** The system never changes while the page is open. */
const unchanging = () => () => {}

/** Whether the install command was just copied, for a moment. */
function useCopied() {
  const [copied, setCopied] = useState(false)
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined)
  const copy = async (command: string) => {
    await navigator.clipboard.writeText(command)
    setCopied(true)
    clearTimeout(timer.current)
    timer.current = setTimeout(() => setCopied(false), 2000)
  }
  return { copied, copy }
}

/** The install command in a field of its own, copied by the button at its end. */
function CommandField({
  command,
  prompt = "$",
  className,
}: {
  command: string
  prompt?: string
  className?: string
}) {
  const { copied, copy } = useCopied()
  return (
    <div
      className={cn(
        "flex max-w-full items-center gap-3 rounded-full border bg-muted py-1 pr-1 pl-5",
        className
      )}
    >
      <code className="min-w-0 flex-1 overflow-x-auto text-left font-mono text-sm whitespace-nowrap">
        <span className="text-muted-foreground select-none">{prompt} </span>
        {command}
      </code>
      <button
        type="button"
        aria-label="Copy the install command"
        onClick={() => copy(command)}
        className={buttonVariants({ variant: "ghost", size: "icon-sm" })}
      >
        {copied ? <CheckIcon /> : <CopyIcon />}
      </button>
    </div>
  )
}

/** Downloads Prune for the reader's system, with every other file behind the chevron, beside
 * what the page passes in. The system's install command is above, in a field. */
export function DownloadButton({ children }: { children?: ReactNode }) {
  const primary = useSyncExternalStore(unchanging, offered, () => DOWNLOADS[0])
  const system = PLATFORMS.find(({ platform }) => platform === primary.platform)
  return (
    <div className="mt-8 flex max-w-full flex-col items-center gap-4">
      {system?.command && (
        <CommandField
          command={system.command}
          prompt={system.platform === "windows" ? "PS>" : "$"}
        />
      )}
      <div className="flex flex-wrap justify-center gap-3">
        <div className="flex">
          <a
            href={primary.url}
            className={cn(
              buttonVariants({ size: "lg" }),
              "rounded-r-none pr-3.5"
            )}
          >
            <OSIcon os={primary.platform} />
            Download for {system?.name}
          </a>
          <DropdownMenu>
            <DropdownMenuTrigger
              aria-label="Every download"
              className={cn(
                buttonVariants({ size: "icon-lg" }),
                "w-9 rounded-l-none border-l-background/[calc(var(--opacity-color-tint-stronger)*100%)]"
              )}
            >
              <ChevronDownIcon />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-72">
              {PLATFORMS.map(({ platform, name }, index) => (
                <Fragment key={platform}>
                  {index > 0 && <DropdownMenuSeparator />}
                  <DropdownMenuGroup>
                    <DropdownMenuLabel>{name}</DropdownMenuLabel>
                    {DOWNLOADS.filter(
                      (download) => download.platform === platform
                    ).map(({ title, detail, url }) => (
                      <DropdownMenuItem
                        key={url}
                        render={<a href={url} />}
                        className="items-start"
                      >
                        <OSIcon os={platform} className="mt-0.5" />
                        <span className="flex flex-col gap-0.5">
                          {title}
                          <span className="text-xs font-normal text-muted-foreground">
                            {detail}
                          </span>
                        </span>
                      </DropdownMenuItem>
                    ))}
                  </DropdownMenuGroup>
                </Fragment>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
        {children}
      </div>
      {primary.platform === "macos" && <MacNote />}
    </div>
  )
}

/** Until Prune is notarized, macOS blocks a zip downloaded in a browser; the command doesn't. */
function MacNote() {
  return (
    <p className="max-w-md text-center text-xs text-pretty text-muted-foreground">
      The command above is the easy way on a Mac. If you download the zip
      instead and macOS says it can't verify Prune, run{" "}
      <code className="font-mono">xattr -cr /Applications/Prune.app</code> once,
      or open it from System Settings → Privacy &amp; Security → Open Anyway.
    </p>
  )
}

/** Every system's install command, each with its own copy button, and its files beneath. */
export function InstallCommands() {
  return (
    <div className="flex flex-col divide-y">
      {PLATFORMS.map(({ platform, name, command }) => (
        <div
          key={platform}
          className="flex flex-col gap-3 py-6 first:pt-0 last:pb-0 sm:flex-row sm:items-start sm:gap-6"
        >
          <div className="flex h-10 w-28 shrink-0 items-center gap-2 font-medium">
            <OSIcon os={platform} className="size-4" />
            {name}
          </div>
          <div className="flex min-w-0 flex-1 flex-col gap-2">
            {command ? (
              <CommandField
                command={command}
                prompt={platform === "windows" ? "PS>" : "$"}
              />
            ) : (
              <p className="flex h-10 items-center pl-5 text-sm text-muted-foreground">
                Download the APK and open it. Prune updates itself from then on.
              </p>
            )}
            <div className="flex flex-wrap gap-x-4 gap-y-1 pl-5 text-sm text-muted-foreground">
              {DOWNLOADS.filter(
                (download) => download.platform === platform
              ).map(({ title, url }) => (
                <a
                  key={url}
                  href={url}
                  className="underline-offset-4 hover:text-foreground hover:underline"
                >
                  {title} ({url.split("/").pop()})
                </a>
              ))}
            </div>
          </div>
        </div>
      ))}
      <div className="flex flex-col gap-3 py-6 last:pb-0 sm:flex-row sm:items-start sm:gap-6">
        <div className="flex h-10 w-28 shrink-0 items-center gap-2 font-medium">
          <OSIcon os="macos" className="size-4" />
          iPhone
        </div>
        <div className="flex min-w-0 flex-1 flex-col gap-2">
          <p className="flex min-h-10 items-center pl-5 text-pretty text-muted-foreground">
            <span>
              Sideload the app with{" "}
              <a
                href={ALTSTORE_URL}
                className="text-foreground underline-offset-4 hover:underline"
              >
                AltStore
              </a>{" "}
              or{" "}
              <a
                href={SIDESTORE_URL}
                className="text-foreground underline-offset-4 hover:underline"
              >
                SideStore
              </a>
              , which sign it with your own Apple ID. iOS 17 or later.
            </span>
          </p>
          <div className="flex flex-wrap gap-x-4 gap-y-1 pl-5 text-sm text-muted-foreground">
            <a
              href={IPA_URL}
              className="underline-offset-4 hover:text-foreground hover:underline"
            >
              iPhone and iPad (Prune.ipa)
            </a>
          </div>
        </div>
      </div>
    </div>
  )
}
