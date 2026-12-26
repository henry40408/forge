ALTER TABLE settings ADD COLUMN ntfy_user TEXT;
ALTER TABLE settings ADD COLUMN ntfy_password TEXT
    CHECK ((ntfy_user IS NULL) = (ntfy_password IS NULL)
        AND (ntfy_token IS NULL OR ntfy_password IS NULL));
