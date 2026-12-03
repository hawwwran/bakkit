# SPDX-License-Identifier: AGPL-3.0-or-later
# Development and CI image only; production is ordinary shared hosting.
# Image pinned by digest, see docs/adr/0002-toolchain-and-dependency-pinning.md.
FROM php:8.5.12-fpm@sha256:baf3ea13a8207fa18e1011bad1016e8b5e59fc974c6966d0efa6f36a16f875f0

# pdo_mysql builds from the PHP source already in the image: nothing is downloaded.
RUN docker-php-ext-install -j2 pdo_mysql \
    && mkdir -p /var/lib/bakkit/storage \
    && chown -R www-data:www-data /var/lib/bakkit

# A worker per waiting request, so the twenty simultaneous claims of the
# acceptance tests reach PHP at the same time; idle workers exit again.
RUN printf '[www]\npm = ondemand\npm.max_children = 24\npm.process_idle_timeout = 10s\n' \
    > /usr/local/etc/php-fpm.d/zz-bakkit.conf

USER www-data
