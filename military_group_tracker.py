"""
ArcHive Inc - Military Group Tracker

Simple tool to check whether Roblox users are members of a specific group
and store the results in a local SQLite database.
"""

import requests
import sqlite3
from typing import Optional

DB_NAME = "roblox_military.db"
MILITARY_GROUP_ID = 123456  # <-- Replace with your actual Roblox group ID


def create_database() -> None:
    """Create the users table if it does not exist."""
    with sqlite3.connect(DB_NAME) as conn:
        cursor = conn.cursor()
        cursor.execute("""
            CREATE TABLE IF NOT EXISTS users (
                roblox_id INTEGER PRIMARY KEY,
                in_military_group BOOLEAN NOT NULL
            )
        """)
        conn.commit()


def check_group_membership(user_id: int) -> Optional[bool]:
    """
    Check if a user is in the configured military group.
    Returns True / False, or None if the request failed.
    """
    url = f"https://groups.roblox.com/v2/users/{user_id}/groups/roles"
    try:
        response = requests.get(url, timeout=10)
        response.raise_for_status()
    except requests.RequestException as e:
        print(f"Error fetching user data: {e}")
        return None

    data = response.json()
    for group in data.get("data", []):
        if group.get("group", {}).get("id") == MILITARY_GROUP_ID:
            return True
    return False


def insert_into_database(user_id: int, is_member: bool) -> None:
    """Insert or update a user's group membership status."""
    with sqlite3.connect(DB_NAME) as conn:
        cursor = conn.cursor()
        cursor.execute("""
            INSERT INTO users (roblox_id, in_military_group)
            VALUES (?, ?)
            ON CONFLICT(roblox_id) DO UPDATE SET
                in_military_group = excluded.in_military_group
        """, (user_id, is_member))
        conn.commit()


def main() -> None:
    create_database()

    user_id_input = input("Enter Roblox User ID: ").strip()
    if not user_id_input.isdigit():
        print("Invalid User ID. Must be a number.")
        return

    user_id = int(user_id_input)
    is_member = check_group_membership(user_id)

    if is_member is None:
        print("Could not determine membership status.")
        return

    insert_into_database(user_id, is_member)
    status = "in" if is_member else "not in"
    print(f"User {user_id} is {status} the military group.")


if __name__ == "__main__":
    main()
