<?php

namespace App\Jobs;

use Illuminate\Contracts\Queue\ShouldQueue;
use Illuminate\Foundation\Queue\Queueable;

/** Sent from Rust: public properties of scalar and array types. */
class Ping implements ShouldQueue
{
    use Queueable;

    public int $id;

    public string $from;

    public array $tags;

    public function handle(): void
    {
        logger()->info("PHP handled Ping {$this->id} from {$this->from}", ['tags' => $this->tags]);
    }
}
