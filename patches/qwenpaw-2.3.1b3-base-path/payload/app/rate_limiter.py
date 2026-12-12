# -*- coding: utf-8 -*-
"""Rate limiting utilities for authentication endpoints."""
import time
from collections import defaultdict, deque
from typing import Dict, Deque


class LoginRateLimiter:
    """In-memory rate limiter for login attempts
    to prevent brute-force attacks."""

    def __init__(self):
        # Track login attempts
        self.ip_attempts: Dict[str, Deque[tuple]] = defaultdict(
            lambda: deque(maxlen=300),
        )

        # Track locked IPs: {ip: unlock_timestamp}
        self.locked_ips: Dict[str, float] = {}

        # Track login attempts by username:
        # {username: [(timestamp, success), ...]}
        self.user_attempts: Dict[str, Deque[tuple]] = defaultdict(
            lambda: deque(maxlen=100),
        )

        # Configuration - IP dimension
        self.ip_max_failed_per_minute = 50  # Rule 1: Max failed attempts
        self.ip_max_total_per_minute = 200  # Rule 2: Max total requests
        self.ip_max_usernames_per_minute = 30  # Rule 3: Max unique usernames
        self.ip_lock_duration = 15 * 60  # 15 minutes
        self.max_tracked_ips = 10000
        self.max_tracked_users = 10000

    @staticmethod
    def _bound_mapping(mapping: Dict[str, Deque[tuple]], limit: int) -> None:
        while len(mapping) > limit:
            mapping.pop(next(iter(mapping)))

    def _cleanup_ip(self, ip_address: str) -> None:
        attempts = self.ip_attempts.get(ip_address)
        if attempts is None:
            return
        self._cleanup_old_attempts(attempts)
        if not attempts:
            self.ip_attempts.pop(ip_address, None)

    def _cleanup_old_attempts(self, attempts_deque: Deque[tuple]) -> None:
        """Remove attempts older than 1 minute."""
        cutoff_time = time.time() - 60  # 60 seconds
        while attempts_deque and attempts_deque[0][0] < cutoff_time:
            attempts_deque.popleft()

    def is_ip_locked(self, ip_address: str) -> bool:
        """Check if an IP is currently locked."""
        if ip_address in self.locked_ips:
            if time.time() < self.locked_ips[ip_address]:
                return True
            else:
                # Lock expired, remove from locked list
                del self.locked_ips[ip_address]
        return False

    def is_ip_rate_limited(self, ip_address: str) -> bool:
        """Check if an IP violates any of the three rate limiting rules."""
        # Clean up old attempts without creating attacker-controlled keys.
        self._cleanup_ip(ip_address)

        attempts = list(self.ip_attempts.get(ip_address, ()))
        if not attempts:
            return False

        # Rule 1: Check failed attempts count
        failed_count = sum(1 for _, success, _ in attempts if not success)
        if failed_count >= self.ip_max_failed_per_minute:
            return True

        # Rule 2: Check total request frequency
        total_count = len(attempts)
        if total_count >= self.ip_max_total_per_minute:
            return True

        # Rule 3: Check unique usernames count
        unique_usernames = set(username for _, _, username in attempts)
        if len(unique_usernames) >= self.ip_max_usernames_per_minute:
            return True

        return False

    def is_ip_limited(self, ip_address: str) -> bool:
        """Check if an IP is currently rate-limited or locked."""
        return self.is_ip_locked(ip_address) or self.is_ip_rate_limited(
            ip_address,
        )

    def user_delay_seconds(self, username: str) -> int:
        """Return a bounded account delay without locking the account."""
        attempts = self.user_attempts.get(username)
        if attempts is None:
            return 0
        self._cleanup_old_attempts(attempts)
        failed = sum(1 for _, success in attempts if not success)
        if failed < 5:
            return 0
        return min(30, 1 << min(failed - 5, 5))

    def record_login_attempt(
        self,
        ip_address: str,
        username: str,
        success: bool,
    ) -> None:
        """Record a login attempt."""
        timestamp = time.time()

        # Record attempt for IP (with username for tracking unique accounts)
        self.ip_attempts[ip_address].append((timestamp, success, username))

        # Record attempt for user
        self.user_attempts[username].append((timestamp, success))
        self._bound_mapping(self.ip_attempts, self.max_tracked_ips)
        self._bound_mapping(self.user_attempts, self.max_tracked_users)
        expired = [ip for ip, unlock in self.locked_ips.items() if unlock <= timestamp]
        for ip in expired:
            self.locked_ips.pop(ip, None)
        if len(self.locked_ips) > self.max_tracked_ips:
            for ip in list(self.locked_ips)[: len(self.locked_ips) - self.max_tracked_ips]:
                self.locked_ips.pop(ip, None)

        if success:
            # On successful login, clear failed attempts for this user
            self._cleanup_old_attempts(self.user_attempts[username])
            self.user_attempts[username] = deque(
                [
                    (ts, succ)
                    for ts, succ in self.user_attempts[username]
                    if succ
                ],
                maxlen=100,
            )
        else:
            self._cleanup_old_attempts(self.user_attempts[username])

            # Check if IP should be locked based on rate limiting rules
            if self.is_ip_rate_limited(ip_address):
                self.locked_ips[ip_address] = timestamp + self.ip_lock_duration

    def clear_user_failed_attempts(self, username: str) -> None:
        """Clear failed login attempts for a user."""
        attempts = self.user_attempts.get(username)
        if attempts is None:
            return
        self._cleanup_old_attempts(attempts)
        self.user_attempts[username] = deque(
            [(ts, succ) for ts, succ in attempts if succ],
            maxlen=100,
        )


# Global rate limiter instance
rate_limiter = LoginRateLimiter()
