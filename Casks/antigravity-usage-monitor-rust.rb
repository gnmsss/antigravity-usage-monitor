cask "antigravity-usage-monitor-rust" do
  arch arm: "arm64", intel: "x64"

  version "0.7.1"
  sha256 arm:   "0b618830673a66d443090bb8117c365db0f42bf2bf2ae8e1de0fe36c2cdcc7c7",
         intel: "16128a90925d5568445976af3cb80c6cdd6ab744b4a603549805e37239e34a2d"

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
