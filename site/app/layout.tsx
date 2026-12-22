import type { Metadata } from "next";
import "./globals.css";

export const metadata: Metadata = {
  title: "NetFusion — use all your internet connections at once",
  description:
    "NetFusion is a native Linux desktop app, written in Rust, that manages several internet connections at once: load balancing, failover, live monitoring, Wi-Fi management and speed tests.",
  openGraph: {
    title: "NetFusion",
    description: "Use all your internet connections at once. Native Linux, written in Rust.",
    type: "website",
  },
};

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en">
      <body>{children}</body>
    </html>
  );
}
