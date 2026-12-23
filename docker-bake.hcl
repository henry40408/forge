variable "VERSION" {
  default = "dev"
}

variable "COMMIT" {
  default = ""
}

variable "LATEST" {
  default = false
}

group "default" {
  targets = ["feedd"]
}

target "feedd" {
  target    = "feedd"
  platforms = ["linux/amd64", "linux/arm64"]
  args = {
    FORGE_VERSION = COMMIT == "" ? VERSION : "${VERSION} (${substr(COMMIT, 0, 7)})"
  }
  tags = concat(
    ["ghcr.io/henry40408/feedd:${VERSION}"],
    LATEST ? ["ghcr.io/henry40408/feedd:latest"] : [],
  )
  labels = {
    "org.opencontainers.image.source" = "https://github.com/henry40408/forge"
  }
}
