cask "antigravity-usage-monitor-rust" do
  arch arm: "arm64", intel: "x64"

  version "0.7.2"
  sha256 arm:   "57f41d4ea791ed224d7c5f382b5fa62bfff20cb6c64036195384e99d5e18d55c",
         intel: "bd0ac808f47a4913321020c3c621cd851d190782b72beb36ccf2a56a16a53d6a"

  url "https://github.com/gnmsss/antigravity-usage-monitor/releases/download/v#{version}/AntigravityUsageMonitor-Rust-v#{version}-macOS-#{arch}.zip"
  name "Antigravity Usage Monitor (Rust + GPUI)"
  desc "Pure Rust + GPUI macOS menu bar monitor for Antigravity official quota and local token usage"
  homepage "https://github.com/gnmsss/antigravity-usage-monitor"

  depends_on macos: ">= :sequoia"

  app "Antigravity Usage Monitor.app"

  postflight do
    system_command "/usr/bin/xattr",
                   args: ["-dr", "com.apple.quarantine", "#{appdir}/Antigravity Usage Monitor.app"],
                   must_succeed: false
  end

  zap trash: [
    "~/Library/Application Support/AntigravityUsageMonitor",
    "~/Library/Preferences/com.cassian.antigravity-usage-monitor.plist",
  ]

  caveats <<~EOS
    This app is ad-hoc self-signed (not notarized by Apple).
    Homebrew automatically cleared the quarantine attribute during installation so you can open it directly.
  EOS
end
