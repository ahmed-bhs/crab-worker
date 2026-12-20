# A Laravel 13 application with the jobs of tests/interop/laravel.sh.
FROM php:8.4-cli
RUN apt-get update && apt-get install -y --no-install-recommends git unzip libpq-dev \
 && yes '' | pecl install redis && docker-php-ext-enable redis \
 && docker-php-ext-install pdo_pgsql \
 && rm -rf /var/lib/apt/lists/*
COPY --from=composer:2 /usr/bin/composer /usr/bin/composer
ENV COMPOSER_ALLOW_SUPERUSER=1
WORKDIR /app
RUN composer create-project 'laravel/laravel:^13.0' . --no-interaction --prefer-dist
COPY app/ /app/app/
COPY routes-console.php /app/routes/console.php
