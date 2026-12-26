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
  targets = ["feedd", "hushd", "pingd"]
}

target "deps" {
  target     = "deps"
  cache-from = ["type=gha"]
  output     = ["type=cacheonly"]
}

target "feedd" {
  target     = "feedd"
  platforms  = ["linux/amd64", "linux/arm64"]
  cache-from = ["type=gha"]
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

target "hushd" {
  target     = "hushd"
  platforms  = ["linux/amd64", "linux/arm64"]
  cache-from = ["type=gha"]
  args = {
    FORGE_VERSION = COMMIT == "" ? VERSION : "${VERSION} (${substr(COMMIT, 0, 7)})"
  }
  tags = concat(
    ["ghcr.io/henry40408/hushd:${VERSION}"],
    LATEST ? ["ghcr.io/henry40408/hushd:latest"] : [],
  )
  labels = {
    "org.opencontainers.image.source" = "https://github.com/henry40408/forge"
  }
}

target "pingd" {
  target     = "pingd"
  platforms  = ["linux/amd64", "linux/arm64"]
  cache-from = ["type=gha"]
  args = {
    FORGE_VERSION = COMMIT == "" ? VERSION : "${VERSION} (${substr(COMMIT, 0, 7)})"
  }
  tags = concat(
    ["ghcr.io/henry40408/pingd:${VERSION}"],
    LATEST ? ["ghcr.io/henry40408/pingd:latest"] : [],
  )
  labels = {
    "org.opencontainers.image.source" = "https://github.com/henry40408/forge"
  }
}
