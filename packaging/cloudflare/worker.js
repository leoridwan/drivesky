// DriveSky Release Manifest Edge Worker (Zero-Telemetry, Read-Only)
// Deployed ONLY when explicitly requested by the user.
export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.pathname === "/releases/latest.json") {
      const repo = env.GITHUB_REPO || "leoridwan/drivesky";
      const version = env.LATEST_VERSION || "0.1.0";
      return Response.json(
        {
          name: "DriveSky",
          version,
          license: "MIT",
          repository: `https://github.com/${repo}`,
          downloads: {
            windows_msi: `https://github.com/${repo}/releases/download/v${version}/DriveSky-${version}-x64.msi`,
            windows_portable: `https://github.com/${repo}/releases/download/v${version}/DriveSky-${version}-windows-x64-portable.zip`,
            macos_arm64_dmg: `https://github.com/${repo}/releases/download/v${version}/DriveSky-${version}-macos-arm64.dmg`,
          },
          telemetry: false,
        },
        {
          headers: {
            "cache-control": "public, max-age=300",
            "x-content-type-options": "nosniff",
          },
        },
      );
    }
    return new Response("DriveSky Release Manifest Service", { status: 200 });
  },
};
