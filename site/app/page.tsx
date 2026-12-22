import { REPO_URL, assetLabel, formatDate, formatSize, getReleases } from "@/lib/releases";
import { DashboardIllustration } from "./illustration";

export const revalidate = 600;

const features = [
  { t: "Load balancing", d: "Spread separate connections across Wi-Fi, Ethernet and USB tethering, with optional weights per adapter." },
  { t: "Automatic failover", d: "Health probes bound to each adapter. When one goes down, traffic moves; when it recovers, it moves back." },
  { t: "Live monitoring", d: "Per-adapter throughput, 60 s to 1 h windows, units from B/s to Gbps, and stored history with CSV and JSON export." },
  { t: "Per-app view", d: "See which of your own TCP connections use which adapter. Other processes are shown honestly as unattributed." },
  { t: "Wi-Fi manager", d: "Scan, connect and forget networks through NetworkManager. Passwords never touch disk in plaintext." },
  { t: "Interface-bound speed test", d: "Tests the adapter you pick and never silently falls back to another one." },
];

const safety = [
  "The window never runs as root. A small PolicyKit helper does the privileged part.",
  "No shell, ever. Routing changes are typed operations run with execve.",
  "Every change is reversible, and the helper re-validates each plan itself.",
  "Demo mode is clearly labelled as simulated. Normal mode only shows real data.",
];

const honest = [
  "Load balancing spreads separate connections. It does not make a single download faster.",
  "Bonding one connection across links needs a server on the other end. It is documented as a design, not shipped.",
  "Per-app traffic is TCP only and covers your own processes.",
  "Not yet verified on real hardware: NetworkManager D-Bus, the pkexec prompt, the per-app launcher and a real internet speed test. See the feature table in the docs.",
];

export default async function Home() {
  const releases = await getReleases();
  const latest = releases[0];

  return (
    <main>
      <header className="nav">
        <a className="brand" href="#top">
          <span className="logo" aria-hidden="true" />
          NetFusion
        </a>
        <nav>
          <a href="#features">Features</a>
          <a href="#download">Download</a>
          <a href="#honest">Limits</a>
          <a href={REPO_URL}>GitHub</a>
        </nav>
      </header>

      <section id="top" className="hero">
        <p className="eyebrow">Native Linux · Rust · Open source</p>
        <h1>
          Use all your internet connections <span className="grad">at once.</span>
        </h1>
        <p className="lead">
          NetFusion is a desktop app for Zorin OS and Ubuntu that balances traffic across Wi-Fi, Ethernet and phone tethering, fails over when a link drops, and shows you exactly what each connection is doing.
        </p>
        <div className="cta">
          <a className="btn primary" href="#download">
            {latest ? `Download ${latest.tag}` : "Download"}
          </a>
          <a className="btn" href={REPO_URL}>
            View source
          </a>
        </div>
        <DashboardIllustration />
      </section>

      <section id="features" className="section">
        <h2>What it does</h2>
        <div className="grid">
          {features.map((f) => (
            <article key={f.t} className="card">
              <h3>{f.t}</h3>
              <p>{f.d}</p>
            </article>
          ))}
        </div>
      </section>

      <section className="section split">
        <div>
          <h2>Built to be safe on your system</h2>
          <ul className="ticks">
            {safety.map((s) => (
              <li key={s}>{s}</li>
            ))}
          </ul>
        </div>
        <div className="panel">
          <p className="mono">$ netfusion --demo</p>
          <p className="muted">Try every page with simulated data. Nothing is changed on your machine.</p>
        </div>
      </section>

      <section id="download" className="section">
        <h2>Download</h2>
        {releases.length === 0 ? (
          <div className="card">
            <p>
              Release downloads are listed on GitHub: <a href={`${REPO_URL}/releases`}>{REPO_URL}/releases</a>
            </p>
          </div>
        ) : (
          <div className="releases">
            {releases.map((r, i) => (
              <article key={r.tag} className="card release">
                <div className="rhead">
                  <h3>
                    {r.name}
                    {i === 0 && <span className="badge">Latest</span>}
                    {r.prerelease && <span className="badge warn">Pre-release</span>}
                  </h3>
                  <span className="muted">{formatDate(r.date)}</span>
                </div>
                <ul className="assets">
                  {r.assets.map((a) => (
                    <li key={a.name}>
                      <a className="dl" href={a.url}>
                        <span className="aname">{a.name}</span>
                        <span className="adesc">{assetLabel(a.name)}</span>
                        <span className="asize">{formatSize(a.size)}</span>
                      </a>
                    </li>
                  ))}
                </ul>
                <a className="notes" href={r.url}>
                  Release notes on GitHub →
                </a>
              </article>
            ))}
          </div>
        )}
        <div className="install">
          <h3>Install on Zorin OS / Ubuntu</h3>
          <pre>
            <code>{`sudo apt install ./netfusion_0.1.0_amd64.deb
netfusion --demo   # try it with simulated data first`}</code>
          </pre>
          <p className="muted">Check the download against SHA256SUMS before installing. Requires NetworkManager, which Zorin OS includes.</p>
        </div>
      </section>

      <section id="honest" className="section">
        <h2>Honest about the limits</h2>
        <ul className="ticks dim">
          {honest.map((s) => (
            <li key={s}>{s}</li>
          ))}
        </ul>
      </section>

      <footer className="foot">
        <span>NetFusion · MIT licence</span>
        <a href={REPO_URL}>Source on GitHub</a>
      </footer>
    </main>
  );
}
