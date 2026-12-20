# A plain Symfony app whose worker consumes the bench messages: bench/compare.sh.
FROM php:8.4-cli

RUN apt-get update \
 && apt-get install -y --no-install-recommends librabbitmq-dev git unzip time procps bc \
 && pecl install amqp \
 && yes '' | pecl install redis \
 && docker-php-ext-enable amqp redis \
 && docker-php-ext-install opcache \
 && printf 'opcache.enable_cli=1\nmemory_limit=512M\n' > /usr/local/etc/php/conf.d/bench.ini \
 && rm -rf /var/lib/apt/lists/*

COPY --from=composer:2 /usr/bin/composer /usr/bin/composer

ENV APP_ENV=prod APP_DEBUG=0 COMPOSER_ALLOW_SUPERUSER=1
WORKDIR /app

RUN composer create-project symfony/skeleton . --no-interaction \
 && composer require --no-interaction symfony/messenger symfony/amqp-messenger symfony/redis-messenger \
      symfony/serializer symfony/property-access amphp/parallel

COPY app/ /app/
COPY measure.sh /usr/local/bin/measure
RUN cat .env.bench >> .env && rm -rf var/cache && bin/console cache:warmup
