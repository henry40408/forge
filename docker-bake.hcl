variable "VERSION" {
  default = "dev"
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
  tags = concat(
    ["ghcr.io/henry40408/feedd:${VERSION}"],
    LATEST ? ["ghcr.io/henry40408/feedd:latest"] : [],
  )
  labels = {
    "org.opencontainers.image.source" = "https://github.com/henry40408/forge"
  }
}
