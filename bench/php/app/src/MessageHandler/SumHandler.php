<?php

namespace App\MessageHandler;

use App\Message\Sum;
use Symfony\Component\DependencyInjection\Attribute\Autowire;
use Symfony\Component\Messenger\Attribute\AsMessageHandler;

/** Same work as the Rust bench handler: add, then wait WAIT_MS as if calling an API. */
#[AsMessageHandler]
final class SumHandler
{
    public function __construct(#[Autowire(env: 'int:WAIT_MS')] private int $waitMs)
    {
    }

    public function __invoke(Sum $message): void
    {
        $total = $message->a + $message->b;
        if ($this->waitMs > 0) {
            usleep($this->waitMs * 1000);
        }
    }
}
