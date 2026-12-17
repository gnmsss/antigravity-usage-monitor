cask "antigravity-usage-monitor-rust" do
  arch arm: "arm64", intel: "x64"

  version "0.7.0"
  sha256 arm:   "56d06cc31a9483ffbdad4e5bc9905e712610b0069743ef5ecc592728777b3ec8",
         intel: "abf89981e12ed1848f8e03deaf4031dc87adddf40e07216fd4ce256ec65ec57e"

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
