# NOTE: The 'tag' below is automatically updated by scripts/prepare_release.py (run by cargo release)
class Cfait < Formula
  desc "Fast task/TODO manager with CalDAV sync (TUI)"
  homepage "https://git.disroot.org/trougnouf/cfait"
  # Git URL pinned by tag (no tarball sha256): the tag does not exist yet when
  # prepare_release.py runs as a cargo-release pre-release hook, and Homebrew
  # resolves the tag itself at install time.
  url "https://github.com/trougnouf/cfait.git", using: :git, tag: "v1.2.1"
  license "GPL-3.0-or-later"
  head "https://github.com/trougnouf/cfait.git", branch: "master"

  depends_on "rust" => :build

  def install
    # rust-toolchain.toml pins an exact rustup channel + Android targets; Homebrew's rust has no rustup
    rm "rust-toolchain.toml"
    system "cargo", "install", *std_cargo_args
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/cfait --version")
  end
end
