<?php

namespace App\Message;

final class Sum
{
    public function __construct(public int $a = 0, public int $b = 0)
    {
    }
}
