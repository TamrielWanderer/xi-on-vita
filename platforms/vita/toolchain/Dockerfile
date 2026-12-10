# The PS Vita port's toolchain: VitaSDK from its bootstrap script (vdpm,
# pinned by commit) with the libraries the port links.
#
#   docker build -t xi-vita -f platforms/vita/toolchain/Dockerfile platforms/vita/toolchain
#   docker run --rm --user "$(id -u):$(id -g)" -v "$PWD":/src xi-vita \
#       python3 tools/build_vita.py toolchain-check
#   docker run --rm --user "$(id -u):$(id -g)" -v "$PWD":/src xi-vita \
#       python3 tools/build_vita.py probe
#
# The game's package (build_vita.py host) is built from your own FINAL
# FANTASY XI: generated/ must be in the mounted checkout. It is never in the
# image.
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl git bzip2 xz-utils tar coreutils make cmake \
        python3 python3-pip \
 && rm -rf /var/lib/apt/lists/*
RUN pip3 install --break-system-packages capstone pefile pillow

ARG VDPM_COMMIT=3e1cef9b2cfea36dba0ce7b03f32ee6c52499e3b
ENV VITASDK=/usr/local/vitasdk
ENV PATH=${VITASDK}/bin:${PATH}
RUN git clone https://github.com/vitasdk/vdpm /opt/vdpm \
 && git -C /opt/vdpm checkout ${VDPM_COMMIT} \
 && /opt/vdpm/bootstrap-vitasdk.sh --install-dir ${VITASDK}
# kubridge: the guest window. vitaShaRK: the console's shader compiler as a
# library. vitaGL and sdl3: the fallback graphics path.
RUN VDPM_NONINTERACTIVE=1 vdpm install kubridge vitaShaRK vitaGL sdl3 zlib \
 && git config --system --add safe.directory '*'
WORKDIR /src
