cask "antigravity-usage-monitor-rust" do
  arch arm: "arm64", intel: "x64"

  version "0.8.0"
  sha256 arm:   "e585d4b4dc55f83970ac9e26101b8ea18ca65f86fc18eeb117401704f0221925",
         intel: "c6737cc302631f58e6260a7a66ec748e98ddb523521455998ebe26bd2170a1ea"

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
