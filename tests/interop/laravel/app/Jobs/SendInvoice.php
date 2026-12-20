<?php
namespace App\Jobs;

use App\Enums\Priority;
use Carbon\CarbonImmutable;
use Illuminate\Contracts\Queue\ShouldQueue;
use Illuminate\Foundation\Queue\Queueable;

/** Typical job: scalars, nested arrays, nullable, enum, date, protected and private properties. */
class SendInvoice implements ShouldQueue
{
    use Queueable;

    public function __construct(
        public int $orderId,
        public string $email,
        public array $lines,
        public float $total,
        public ?string $note,
        public bool $urgent,
        public Priority $priority,
        public CarbonImmutable $dueAt,
        protected string $currency = 'EUR',
        private int $secret = 42,
    ) {}

    public function handle(): void
    {
        logger()->info('PHP handled SendInvoice', ['orderId' => $this->orderId, 'attempt' => $this->attempts()]);
    }
}
