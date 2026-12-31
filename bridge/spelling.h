// SPDX-License-Identifier: GPL-3.0-or-later
// Finds misspelled words with Enchant, which uses the dictionaries of the desktop.
#pragma once
#include <AK/HashMap.h>
#include <AK/HashTable.h>
#include <AK/Utf16String.h>
#include <LibWebCommon/Page/SpellingError.h>
#include <dlfcn.h>
#include <glib.h>

class Spelling {
public:
    static Spelling& the()
    {
        static auto* spelling = new Spelling;
        return *spelling;
    }
    bool enabled { true };

    // Whether there is a dictionary for a language of the user.
    bool is_available() const { return !m_languages.is_empty(); }

    Vector<Web::SpellingError> check(i64 document, Utf16String const& text)
    {
        Vector<Web::SpellingError> errors;
        if (!enabled || !is_available())
            return errors;
        load();
        // What has a space on both sides is looked at as a whole first, as addresses and the like are no words.
        struct Letter {
            u32 code_point;
            u32 offset;
            u32 end;
        };
        Vector<Letter> token;
        auto is_apostrophe = [](u32 c) { return c == '\'' || c == 0x2019; };
        auto is_letter = [](u32 c) { return g_unichar_isalpha(c) || g_unichar_ismark(c); };
        auto check_token = [&] {
            for (size_t i = 0; i < token.size(); ++i) {
                auto c = token[i].code_point;
                // This includes a.b and a/b, but not the period at the end of a sentence.
                bool joins = c == '.' || c == '/' || c == ':' || c == '\\';
                if (g_unichar_isdigit(c) || c == '@' || c == '_' || c == '#' || (joins && i > 0 && i + 1 < token.size() && is_letter(token[i - 1].code_point) && (c == '/' || is_letter(token[i + 1].code_point) || token[i + 1].code_point == '/')))
                    return;
            }
            for (size_t i = 0; i < token.size();) {
                if (!is_letter(token[i].code_point)) {
                    ++i;
                    continue;
                }
                auto start = i;
                StringBuilder word;
                bool has_small_letter = false;
                while (i < token.size() && (is_letter(token[i].code_point) || (is_apostrophe(token[i].code_point) && i + 1 < token.size() && is_letter(token[i + 1].code_point)))) {
                    auto c = token[i++].code_point;
                    has_small_letter |= !g_unichar_isupper(c);
                    word.append_code_point(c == 0x2019 ? '\'' : c);
                }
                // Abbreviations are in few dictionaries.
                if (!has_small_letter || !is_wrong(document, token[start].code_point, word.to_byte_string()))
                    continue;
                errors.append({ token[start].offset, token[i - 1].end - token[start].offset });
            }
        };
        auto view = text.utf16_view();
        u32 offset = 0;
        for (auto c : view) {
            u32 end = offset + (c > 0xffff ? 2 : 1);
            if (g_unichar_isspace(c)) {
                check_token();
                token.clear_with_capacity();
            } else {
                token.append({ c, offset, end });
            }
            offset = end;
        }
        check_token();
        return errors;
    }

    Vector<Utf16String> guesses(Utf16String const& word)
    {
        Vector<Utf16String> guesses;
        load();
        auto text = plain(word);
        for (auto& language : m_languages) {
            size_t count = 0;
            auto** list = language.dictionary ? m_suggest(language.dictionary, text.characters(), text.length(), &count) : nullptr;
            for (size_t i = 0; i < count && guesses.size() < 5; ++i) {
                auto guess = Utf16String::from_utf8(StringView { list[i], strlen(list[i]) });
                if (!guesses.contains_slow(guess))
                    guesses.append(guess);
            }
            if (list)
                m_free_list(language.dictionary, list);
        }
        return guesses;
    }

    void ignore(i64 document, Utf16String const& word) { m_ignored.ensure(document).set(plain(word)); }
    void forget(i64 document) { m_ignored.remove(document); }
    void learn(Utf16String const& word)
    {
        load();
        auto text = plain(word);
        if (is_available() && m_languages[0].dictionary)
            m_add(m_languages[0].dictionary, text.characters(), text.length());
    }

private:
    // Dictionaries only know the straight apostrophe.
    static ByteString plain(Utf16String const& word) { return MUST(word.utf16_view().to_utf8()).to_byte_string().replace("’"sv, "'"sv, ReplaceMode::All); }

    struct Language {
        ByteString name;
        void* dictionary { nullptr };
        Vector<GUnicodeScript> scripts {};
    };

    // Enchant is not linked, so that Globe also starts where it is missing.
    Spelling()
    {
        auto* library = dlopen("libenchant-2.so.2", RTLD_NOW | RTLD_LOCAL);
        if (!library)
            return;
        auto find = [&](auto& function, char const* name) { return (function = reinterpret_cast<RemoveReference<decltype(function)>>(dlsym(library, name))) != nullptr; };
        void* (*init)();
        int (*exists)(void*, char const*);
        if (!find(init, "enchant_broker_init") || !find(exists, "enchant_broker_dict_exists") || !find(m_request, "enchant_broker_request_dict") || !find(m_check, "enchant_dict_check")
            || !find(m_suggest, "enchant_dict_suggest") || !find(m_add, "enchant_dict_add") || !find(m_free_list, "enchant_dict_free_string_list"))
            return;
        m_broker = init();
        if (!m_broker)
            return;
        auto add = [&](ByteString name) {
            if (!exists(m_broker, name.characters()))
                return false;
            if (!m_languages.contains([&](auto const& language) { return language.name == name; }))
                m_languages.append({ name });
            return true;
        };
        // These go from en_IN to en, for each language that the user has chosen.
        HashTable<ByteString> found;
        for (auto const* const* name = g_get_language_names(); *name; ++name) {
            StringView language { *name, strlen(*name) };
            auto base = ByteString(language.substring_view(0, language.find_any_of("_.@"sv).value_or(language.length())));
            if (language.contains('.') || base == "C" || base == "POSIX" || found.contains(base))
                continue;
            if (add(language))
                found.set(base);
        }
        // Without a dictionary for the language of the user, every word would be wrong in one of another.
        if (auto const* first = g_get_language_names()[0]; m_languages.is_empty() && (!strcmp(first, "C") || !strncmp(first, "C.", 2) || !strcmp(first, "POSIX")))
            add("en_US");
    }

    void load()
    {
        if (exchange(m_is_loaded, true))
            return;
        for (auto& language : m_languages) {
            language.dictionary = m_request(m_broker, language.name.characters());
            // Languages that are not written in Latin letters.
            static constexpr struct {
                StringView language;
                GUnicodeScript script;
            } scripts[] = {
                { "ru"sv, G_UNICODE_SCRIPT_CYRILLIC }, { "uk"sv, G_UNICODE_SCRIPT_CYRILLIC }, { "be"sv, G_UNICODE_SCRIPT_CYRILLIC }, { "bg"sv, G_UNICODE_SCRIPT_CYRILLIC },
                { "mk"sv, G_UNICODE_SCRIPT_CYRILLIC }, { "sr"sv, G_UNICODE_SCRIPT_CYRILLIC }, { "kk"sv, G_UNICODE_SCRIPT_CYRILLIC }, { "mn"sv, G_UNICODE_SCRIPT_CYRILLIC },
                { "el"sv, G_UNICODE_SCRIPT_GREEK }, { "he"sv, G_UNICODE_SCRIPT_HEBREW }, { "ar"sv, G_UNICODE_SCRIPT_ARABIC }, { "fa"sv, G_UNICODE_SCRIPT_ARABIC }, { "ur"sv, G_UNICODE_SCRIPT_ARABIC },
                { "hi"sv, G_UNICODE_SCRIPT_DEVANAGARI }, { "mr"sv, G_UNICODE_SCRIPT_DEVANAGARI }, { "ne"sv, G_UNICODE_SCRIPT_DEVANAGARI }, { "bn"sv, G_UNICODE_SCRIPT_BENGALI },
                { "gu"sv, G_UNICODE_SCRIPT_GUJARATI }, { "ta"sv, G_UNICODE_SCRIPT_TAMIL }, { "te"sv, G_UNICODE_SCRIPT_TELUGU }, { "si"sv, G_UNICODE_SCRIPT_SINHALA }, { "bo"sv, G_UNICODE_SCRIPT_TIBETAN },
                { "th"sv, G_UNICODE_SCRIPT_THAI }, { "lo"sv, G_UNICODE_SCRIPT_LAO }, { "ko"sv, G_UNICODE_SCRIPT_HANGUL }, { "ka"sv, G_UNICODE_SCRIPT_GEORGIAN }, { "hy"sv, G_UNICODE_SCRIPT_ARMENIAN },
            };
            for (auto const& entry : scripts)
                if (language.name.view().substring_view(0, language.name.find('_').value_or(language.name.length())) == entry.language)
                    language.scripts.append(entry.script);
            if (language.scripts.is_empty())
                language.scripts.append(G_UNICODE_SCRIPT_LATIN);
        }
    }

    // A word is only wrong if a dictionary has words in its script, but none of them has this one.
    bool is_wrong(i64 document, u32 first, ByteString const& word)
    {
        if (auto ignored = m_ignored.get(document); ignored.has_value() && ignored->contains(word))
            return false;
        bool wrong = false;
        for (auto& language : m_languages) {
            if (!language.dictionary || !language.scripts.contains_slow(g_unichar_get_script(first)))
                continue;
            if (m_check(language.dictionary, word.characters(), word.length()) <= 0)
                return false;
            wrong = true;
        }
        return wrong;
    }

    void* m_broker { nullptr };
    void* (*m_request)(void*, char const*) { nullptr };
    int (*m_check)(void*, char const*, ssize_t) { nullptr };
    char** (*m_suggest)(void*, char const*, ssize_t, size_t*) { nullptr };
    void (*m_add)(void*, char const*, ssize_t) { nullptr };
    void (*m_free_list)(void*, char**) { nullptr };
    Vector<Language> m_languages;
    bool m_is_loaded { false };
    HashMap<i64, HashTable<ByteString>> m_ignored;
};
