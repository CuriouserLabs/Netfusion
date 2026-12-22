export const REPO = "CuriouserLabs/Netfusion";
export const REPO_URL = `https://github.com/${REPO}`;

export type Asset = { name: string; size: number; url: string; downloads: number };
export type Release = {
  tag: string;
  name: string;
  date: string;
  notes: string;
  url: string;
  prerelease: boolean;
  assets: Asset[];
};

type GhAsset = { name: string; size: number; browser_download_url: string; download_count: number };
type GhRelease = {
  tag_name: string;
  name: string | null;
  published_at: string | null;
  body: string | null;
  html_url: string;
  draft: boolean;
  prerelease: boolean;
  assets: GhAsset[];
};

/**
 * Reads releases from the GitHub API at build time and again every 10 minutes (ISR).
 * An optional GITHUB_TOKEN raises the rate limit. If the repository is private or the
 * API fails, this returns an empty list and the page falls back to the Releases link.
 */
export async function getReleases(): Promise<Release[]> {
  try {
    const headers: Record<string, string> = { Accept: "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28" };
    if (process.env.GITHUB_TOKEN) headers.Authorization = `Bearer ${process.env.GITHUB_TOKEN}`;
    const res = await fetch(`https://api.github.com/repos/${REPO}/releases?per_page=20`, { headers, next: { revalidate: 600 } });
    if (!res.ok) return [];
    const data = (await res.json()) as GhRelease[];
    return data
      .filter((r) => !r.draft)
      .map((r) => ({
        tag: r.tag_name,
        name: r.name || r.tag_name,
        date: r.published_at ?? "",
        notes: r.body ?? "",
        url: r.html_url,
        prerelease: r.prerelease,
        assets: r.assets.map((a) => ({ name: a.name, size: a.size, url: a.browser_download_url, downloads: a.download_count })),
      }));
  } catch {
    return [];
  }
}

export function formatSize(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${bytes} B`;
}

export function formatDate(iso: string): string {
  if (!iso) return "";
  return new Date(iso).toLocaleDateString("en-GB", { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" });
}

export function assetLabel(name: string): string {
  if (name.endsWith(".deb")) return "Debian / Ubuntu / Zorin package";
  if (name.endsWith(".tar.gz")) return "Portable archive (Linux x86_64)";
  if (name === "SHA256SUMS") return "Checksums";
  return "File";
}
