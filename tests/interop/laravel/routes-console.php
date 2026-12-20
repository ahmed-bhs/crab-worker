<?php

use App\Enums\Priority;
use App\Jobs\SendInvoice;
use Carbon\CarbonImmutable;
use Illuminate\Support\Facades\Artisan;

// php artisan crab:dispatch 1 2 13: one SendInvoice per order, on the `rust` queue.
Artisan::command('crab:dispatch {orders*}', function (array $orders) {
    foreach ($orders as $order) {
        SendInvoice::dispatch(
            (int) $order,
            'ada@example.com',
            [['sku' => 'A1', 'qty' => 2], ['sku' => 'B2', 'qty' => 1]],
            39.0,
            null,
            true,
            Priority::High,
            CarbonImmutable::parse('2026-12-31 10:00:00', 'UTC'),
        )->onQueue('rust');
    }
    $this->info('dispatched '.count($orders).' job(s)');
});
