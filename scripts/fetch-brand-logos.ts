/**
 * Downloads each integration's logo from Logo.dev into src/assets/logos/ and
 * records where it came from in SOURCES.md.
 *
 * Run by hand when a brand is added or its logo changes, with a Logo.dev
 * publishable key (https://www.logo.dev/dashboard):
 *   LOGO_DEV_TOKEN=pk_... bun scripts/fetch-brand-logos.ts [id...]
 *
 * The app never fetches logos itself; it ships these files, so Logo.dev never
 * sees which apps or providers a user has.
 */
import { mkdir, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";

interface Brand {
  /** File name stem, and the key the app looks logos up by. */
  id: string;
  name: string;
  /** The domain Logo.dev knows the brand by. */
  domain: string;
}

const BRANDS: Brand[] = [
  // Meeting platforms
  { id: "zoom", name: "Zoom", domain: "zoom.us" },
  { id: "teams", name: "Microsoft Teams", domain: "teams.microsoft.com" },
  { id: "google_meet", name: "Google Meet", domain: "meet.google.com" },
  { id: "webex", name: "Webex", domain: "webex.com" },
  { id: "slack", name: "Slack", domain: "slack.com" },
  { id: "discord", name: "Discord", domain: "discord.com" },
  // Speech and AI providers
  { id: "openai", name: "OpenAI", domain: "openai.com" },
  { id: "groq", name: "Groq", domain: "groq.com" },
  { id: "deepgram", name: "Deepgram", domain: "deepgram.com" },
  { id: "elevenlabs", name: "ElevenLabs", domain: "elevenlabs.io" },
  { id: "anthropic", name: "Anthropic", domain: "anthropic.com" },
  { id: "openrouter", name: "OpenRouter", domain: "openrouter.ai" },
  { id: "zai", name: "Z.AI", domain: "z.ai" },
  { id: "cerebras", name: "Cerebras", domain: "cerebras.ai" },
  { id: "apple", name: "Apple", domain: "apple.com" },
  { id: "aws", name: "Amazon Web Services", domain: "aws.amazon.com" },
  { id: "ollama", name: "Ollama", domain: "ollama.com" },
  { id: "lmstudio", name: "LM Studio", domain: "lmstudio.ai" },
  { id: "vexa", name: "Vexa", domain: "vexa.ai" },
];

const OUT_DIR = join(import.meta.dir, "..", "src", "assets", "logos");
/** In points; `retina` doubles it, so files are 128px, enough for the largest
 * place the app shows a logo (64pt). */
const SIZE = 64;

const logoUrl = (domain: string, token: string) =>
  `https://img.logo.dev/${encodeURIComponent(domain)}?${new URLSearchParams({
    token,
    size: String(SIZE),
    format: "png",
    retina: "true",
    // Logo.dev answers an unknown domain with a letter monogram; fail instead
    // so a wrong domain doesn't ship a placeholder.
    fallback: "404",
  })}`;

const fetchLogo = async (brand: Brand, token: string) => {
  const response = await fetch(logoUrl(brand.domain, token), {
    signal: AbortSignal.timeout(20_000),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (bytes[0] !== 0x89 || bytes[1] !== 0x50) throw new Error("not a PNG");
  return bytes;
};

const SOURCES_HEADER = `# Brand logo sources

Logos provided by [Logo.dev](https://logo.dev), downloaded once by
\`scripts/fetch-brand-logos.ts\`. They identify the service and are shown small
and unaltered. The app never fetches logos at runtime.

| File | Brand | Domain | Retrieved |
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
  const token = process.env.LOGO_DEV_TOKEN?.trim();
  if (!token?.startsWith("pk_")) {
    console.error("Set LOGO_DEV_TOKEN to a Logo.dev publishable key (pk_...).");
    process.exit(1);
  }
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
      const bytes = await fetchLogo(brand, token);
      for (const file of await readdir(OUT_DIR)) {
        if (file.startsWith(`${brand.id}.`)) await rm(join(OUT_DIR, file));
      }
      for (const [file] of rows) {
        if (file.startsWith(`${brand.id}.`)) rows.delete(file);
      }
      const file = `${brand.id}.png`;
      await writeFile(join(OUT_DIR, file), bytes);
      rows.set(
        file,
        `| \`${file}\` | ${brand.name} | ${brand.domain} | ${today} |`,
      );
      console.log(`${brand.id}: ${brand.domain}`);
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
