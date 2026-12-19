export const dynamic = "force-static";

import type { MetadataRoute } from "next";

export default function manifest(): MetadataRoute.Manifest {
  return {
    name: "Pane",
    short_name: "Pane",
    description: "Local-first AI usage dashboard for quotas, balances, reset times and local CLI token spend.",
    start_url: "/",
    display: "standalone",
    background_color: "#f3f1eb",
    theme_color: "#0066b8",
    icons: [
      { src: "/icon.png", sizes: "512x512", type: "image/png" },
      { src: "/icon.png", sizes: "512x512", type: "image/png", purpose: "maskable" },
    ],
  };
}
