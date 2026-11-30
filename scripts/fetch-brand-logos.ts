/**
 * Downloads each integration's official icon from its own domain into
 * src/assets/logos/ and records where it came from in SOURCES.md.
 *
 * Run once by hand when a brand is added or its icon changes:
 *   bun scripts/fetch-brand-logos.ts [id...]
 *
 * The app never fetches logos itself; it ships these files.
 */
import { mkdir, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";

interface Brand {
  /** File name stem, and the key the app looks logos up by. */
  id: string;
  name: string;
  /** The page whose <link rel="icon"> tags are read. */
  page: string;
  /** The product's own icon, for a page whose favicon is the parent brand's. */
  icon?: string;
}

const BRANDS: Brand[] = [
  // Meeting platforms
  { id: "zoom", name: "Zoom", page: "https://zoom.us/" },
  {
    id: "teams",
    name: "Microsoft Teams",
    page: "https://teams.microsoft.com/",
  },
  {
    id: "google_meet",
    name: "Google Meet",
    page: "https://meet.google.com/",
    // meet.google.com's favicon is the Google "G"; this is Meet's product icon.
    icon: "https://fonts.gstatic.com/s/i/productlogos/meet_2020q4/v1/web-96dp/logo_meet_2020q4_color_2x_web_96dp.png",
  },
  // Speech and cleanup providers
  { id: "openai", name: "OpenAI", page: "https://openai.com/" },
  { id: "groq", name: "Groq", page: "https://groq.com/" },
  { id: "deepgram", name: "Deepgram", page: "https://deepgram.com/" },
  { id: "elevenlabs", name: "ElevenLabs", page: "https://elevenlabs.io/" },
  { id: "anthropic", name: "Anthropic", page: "https://www.anthropic.com/" },
  { id: "openrouter", name: "OpenRouter", page: "https://openrouter.ai/" },
  { id: "zai", name: "Z.AI", page: "https://z.ai/" },
  { id: "cerebras", name: "Cerebras", page: "https://www.cerebras.ai/" },
  { id: "apple", name: "Apple", page: "https://www.apple.com/" },
  { id: "aws", name: "Amazon Web Services", page: "https://aws.amazon.com/" },
];

const OUT_DIR = join(import.meta.dir, "..", "src", "assets", "logos");
const USER_AGENT =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";
const EXTENSIONS: Record<string, string> = {
  "image/svg+xml": "svg",
  "image/png": "png",
};

interface Candidate {
  url: string;
  rel: string;
  type: string;
  size: number;
}

const attr = (tag: string, name: string) =>
  tag.match(new RegExp(`\\b${name}\\s*=\\s*["']([^"']*)["']`, "i"))?.[1] ?? "";

/** Every icon a page links to. */
const candidates = (html: string, base: string): Candidate[] =>
  [...html.matchAll(/<link\b[^>]*>/gi)].flatMap(([tag]) => {
    const rel = attr(tag, "rel").toLowerCase();
    const href = attr(tag, "href");
    if (!href || !/\b(icon|apple-touch-icon|mask-icon)\b/.test(rel)) return [];
    // Safari's mask icon is a single-colour silhouette, not the logo.
    if (rel.includes("mask-icon")) return [];
    const sizes = attr(tag, "sizes").match(/(\d+)x\d+/);
    return [
      {
        url: new URL(href.replace(/&amp;/g, "&"), base).href,
        rel,
        type: attr(tag, "type").toLowerCase(),
        size: sizes ? Number(sizes[1]) : 0,
      },
    ];
  });

const isIco = (c: Candidate) =>
  c.type.includes("icon") || /\.ico(\?|$)/i.test(c.url);
const isSvg = (c: Candidate) =>
  c.type === "image/svg+xml" || /\.svg(\?|$)/i.test(c.url);
const isPng = (c: Candidate) =>
  c.type === "image/png" || /\.png(\?|$)/i.test(c.url);

/** An SVG favicon, else the apple-touch-icon, else the largest PNG, else the
 * largest PNG inside an .ico. */
const rank = (list: Candidate[], origin: string) => [
  ...list.filter(isSvg),
  ...list
    .filter((c) => c.rel.includes("apple-touch-icon"))
    .sort((a, b) => b.size - a.size),
  ...list
    .filter((c) => isPng(c) && !isIco(c) && !c.rel.includes("apple-touch-icon"))
    .sort((a, b) => b.size - a.size),
  // Sites often serve one at the conventional path without linking it.
  { url: `${origin}/apple-touch-icon.png`, rel: "", type: "", size: 0 },
  ...list.filter(isIco),
];

/** The largest PNG image stored in an .ico file, if it has one. */
const pngFromIco = (bytes: Uint8Array) => {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (
    bytes.length < 6 ||
    view.getUint16(0, true) !== 0 ||
    view.getUint16(2, true) !== 1
  )
    return null;
  let best: Uint8Array | null = null;
  let bestSize = 0;
  for (let i = 0; i < view.getUint16(4, true); i++) {
    const entry = 6 + i * 16;
    if (entry + 16 > bytes.length) break;
    const size = bytes[entry] || 256;
    const length = view.getUint32(entry + 8, true);
    const offset = view.getUint32(entry + 12, true);
    const image = bytes.slice(offset, offset + length);
    if (image[0] === 0x89 && image[1] === 0x50 && size > bestSize) {
      best = image;
      bestSize = size;
    }
  }
  return best;
};

const get = (url: string) =>
  fetch(url, {
    headers: { "User-Agent": USER_AGENT, Accept: "*/*" },
    redirect: "follow",
    signal: AbortSignal.timeout(20_000),
  });

const download = async (url: string) => {
  const response = await get(url);
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const type = (response.headers.get("content-type") ?? "")
    .split(";")[0]
    .trim()
    .toLowerCase();
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (type.includes("icon") || /\.ico(\?|$)/i.test(url)) {
    const png = pngFromIco(bytes);
    if (!png) throw new Error("the .ico holds no PNG image");
    return { bytes: png, ext: "png" };
  }
  const head = new TextDecoder().decode(bytes.slice(0, 256)).trimStart();
  const ext =
    EXTENSIONS[type] ??
    (head.startsWith("<svg") || head.startsWith("<?xml")
      ? "svg"
      : bytes[0] === 0x89 && bytes[1] === 0x50
        ? "png"
        : null);
  if (!ext) throw new Error(`not an SVG or PNG (${type || "unknown type"})`);
  return { bytes, ext };
};

const fetchBrand = async (brand: Brand) => {
  const page = await get(brand.page);
  if (!page.ok) throw new Error(`page returned HTTP ${page.status}`);
  const list = rank(
    candidates(await page.text(), page.url),
    new URL(page.url).origin,
  );
  if (brand.icon) list.unshift({ url: brand.icon, rel: "", type: "", size: 0 });
  for (const candidate of list) {
    try {
      return { ...(await download(candidate.url)), url: candidate.url };
    } catch (error) {
      console.warn(`  ${brand.id}: skipped ${candidate.url}: ${error}`);
    }
  }
  throw new Error("no usable SVG or PNG icon");
};

const SOURCES_HEADER = `# Brand logo sources

Each file is the brand's own favicon or touch icon, downloaded once from its
own domain by \`scripts/fetch-brand-logos.ts\`. They identify the service and
are shown small and unaltered. The app never fetches logos at runtime.

| File | Brand | Source | Retrieved |
| ---- | ----- | ------ | --------- |
`;

const readSources = async () => {
  try {
    const text = await readFile(join(OUT_DIR, "SOURCES.md"), "utf8");
    return new Map(
      text
        .split("\n")
        .filter((line) => line.startsWith("| `"))
        .map((line) => [line.match(/`([^`]+)`/)?.[1] ?? "", line]),
    );
  } catch {
    return new Map<string, string>();
  }
};

const main = async () => {
  const only = process.argv.slice(2);
  const brands = only.length
    ? BRANDS.filter((b) => only.includes(b.id))
    : BRANDS;
  await mkdir(OUT_DIR, { recursive: true });
  const rows = await readSources();
  const today = new Date().toISOString().slice(0, 10);
  let failed = 0;

  for (const brand of brands) {
    try {
      const { bytes, ext, url } = await fetchBrand(brand);
      for (const file of await readdir(OUT_DIR)) {
        if (file.startsWith(`${brand.id}.`)) await rm(join(OUT_DIR, file));
      }
      for (const [file] of rows) {
        if (file.startsWith(`${brand.id}.`)) rows.delete(file);
      }
      const file = `${brand.id}.${ext}`;
      await writeFile(join(OUT_DIR, file), bytes);
      rows.set(file, `| \`${file}\` | ${brand.name} | ${url} | ${today} |`);
      console.log(`${brand.id}: ${url}`);
    } catch (error) {
      failed++;
      console.error(`${brand.id}: ${error}`);
    }
  }

  const table = [...rows.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([, line]) => line)
    .join("\n");
  await writeFile(join(OUT_DIR, "SOURCES.md"), `${SOURCES_HEADER}${table}\n`);
  if (failed) process.exitCode = 1;
};

await main();
