class Cfait < Formula
  desc "Fast task/TODO manager with CalDAV sync (TUI)"
  homepage "https://git.disroot.org/trougnouf/cfait"
  url "https://github.com/trougnouf/cfait/archive/refs/tags/v1.2.1.tar.gz"
  sha256 "b4493613c94b5079d7d204d72c900474e3d1f84bab0fb65af999fe54c0877bf7"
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
