/** A drawn illustration of the dashboard, not a screenshot. It is labelled as such. */
export function DashboardIllustration() {
  const wifi = "M0,92 C40,80 70,96 110,70 C150,44 190,60 230,48 C270,36 310,66 350,40 C390,18 430,34 470,26";
  const eth = "M0,110 C40,104 80,112 120,100 C160,90 200,98 240,86 C280,76 320,90 360,78 C400,68 440,74 470,70";
  return (
    <figure className="illus">
      <svg viewBox="0 0 520 190" role="img" aria-label="Illustration of a throughput chart with two adapters">
        <defs>
          <linearGradient id="g1" x1="0" x2="1">
            <stop offset="0" stopColor="#5eead4" />
            <stop offset="1" stopColor="#60a5fa" />
          </linearGradient>
        </defs>
        {[40, 80, 120, 160].map((y) => (
          <line key={y} x1="20" x2="500" y1={y} y2={y} stroke="#ffffff14" />
        ))}
        <g transform="translate(25,10)">
          <path d={eth} fill="none" stroke="#a78bfa" strokeWidth="3" strokeLinecap="round" />
          <path d={wifi} fill="none" stroke="url(#g1)" strokeWidth="3" strokeLinecap="round" />
        </g>
        <g fontFamily="ui-monospace, monospace" fontSize="11" fill="#9ca3af">
          <text x="26" y="182">Ethernet</text>
          <text x="96" y="182">Wi-Fi</text>
        </g>
        <circle cx="18" cy="178" r="4" fill="#a78bfa" transform="translate(-0,0)" />
        <circle cx="88" cy="178" r="4" fill="#5eead4" />
      </svg>
      <figcaption>Illustration with made-up data. Not a screenshot.</figcaption>
    </figure>
  );
}
