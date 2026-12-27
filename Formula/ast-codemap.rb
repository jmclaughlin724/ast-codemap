class AstCodemap < Formula
  desc "Local AST import graph, blast radius, tests, CODEOWNERS & git history for AI"
  homepage "https://jmclaughlin724.github.io/ast-codemap"
  if Hardware::CPU.arm?
    url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v0.6.0/codemap-aarch64-apple-darwin.tar.gz"
    sha256 "3a398a05b8ca90e02a258913abbac84726a67d47b4e69d374f7bf286a474ca0e"
  else
    url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v0.6.0/codemap-x86_64-apple-darwin.tar.gz"
    sha256 "7522a0c273f80facfb71d6c74b0a1eaa31b92e089178d870bb796795e2bb38fd"
  end
  license "MIT"

  depends_on :macos

  def install
    bin.install "codemap"
  end

  test do
    assert_match "codemap #{version}", shell_output("#{bin}/codemap --version")
  end
end
