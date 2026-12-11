ARG DESKTOP_BASE=protocols
FROM debian:trixie-slim AS protocols
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl default-jre-headless openssl python3 zstd \
    && rm -rf /var/lib/apt/lists/*

# This distribution has no maddy package. Use the upstream static binary on amd64.
RUN archive=maddy-0.9.6-x86_64-linux-musl \
    && curl --fail --silent --show-error --location --retry 3 \
       "https://github.com/foxcpp/maddy/releases/download/v0.9.6/${archive}.tar.zst" -o /tmp/maddy.tar.zst \
    && echo '96eb6945c3b08b09602c5965abeafa7143430afd826892d4446c5a9c3f880cdd  /tmp/maddy.tar.zst' | sha256sum -c - \
    && tar -xOf /tmp/maddy.tar.zst "./${archive}/maddy" > /usr/local/bin/maddy \
    && chmod 0755 /usr/local/bin/maddy && rm /tmp/maddy.tar.zst

# Share the existing GreenMail version and digest with the local fixture.
COPY local_demo.py /tmp/local_demo.py
RUN cd /tmp && XDG_CACHE_HOME=/tmp/greenmail-cache python3 -Bc \
    'from local_demo import greenmail_jar; from shutil import copyfile; copyfile(greenmail_jar(), "/opt/greenmail.jar")' \
    && rm -rf /tmp/greenmail-cache /tmp/local_demo.py
ENV GDS_MAIL_GREENMAIL_JAR=/opt/greenmail.jar

FROM ${DESKTOP_BASE} AS packaged
COPY --from=protocols /opt/greenmail.jar /opt/greenmail.jar
COPY --from=protocols /usr/local/bin/maddy /usr/local/bin/maddy
ENV GDS_MAIL_GREENMAIL_JAR=/opt/greenmail.jar
RUN --mount=type=bind,source=client.deb,target=/tmp/client.deb \
    test "$(dpkg-deb -f /tmp/client.deb Package)" = gds-mail \
    && apt-get update && apt-get install -y --no-install-recommends /tmp/client.deb \
        sway grim wtype dbus-daemon python3-pil mesa-vulkan-drivers libgl1-mesa-dri fonts-dejavu-core \
        firefox-esr gnome-keyring python3-jeepney at-spi2-core \
    && rm -rf /var/lib/apt/lists/*
