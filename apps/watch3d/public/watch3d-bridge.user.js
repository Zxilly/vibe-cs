// ==UserScript==
// @name       Watch3D Bridge
// @namespace  https://cs-watch.zxilly.com/
// @version    0.4.1
// @match      https://cs-watch.zxilly.com/*
// @match      http://localhost:*/*
// @match      http://127.0.0.1:*/*
// @match      https://www.youtube.com/*
// @match      https://m.youtube.com/*
// @match      https://www.twitch.tv/*
// @match      https://m.twitch.tv/*
// @match      https://www.bilibili.com/*
// @match      https://m.bilibili.com/*
// @match      https://live.bilibili.com/*
// @match      https://www.douyu.com/*
// @match      https://m.douyu.com/*
// @match      https://player.twitch.tv/?*
// @match      https://player.bilibili.com/player.html?*
// @connect    douyu.com
// @connect    douyucdn.cn
// @connect    douyucdn2.cn
// @connect    douyucdn.com
// @connect    douyutv.com
// @connect    api.live.bilibili.com
// @connect    akamaized.net
// @connect    fragnet.net
// @connect    alicdn.com
// @connect    myqcloud.com
// @connect    qcloudcdn.com
// @connect    volcvideo.com
// @connect    bytefcdn.com
// @connect    byteoversea.com
// @connect    wswebcdn.com
// @connect    cdn20.com
// @connect    *
// @grant      GM_xmlhttpRequest
// @grant      unsafeWindow
// @run-at     document-end
// ==/UserScript==

(function() {
	"use strict";
	var isString = (s) => typeof s === "string";
	var isFunction = (f) => typeof f === "function";
	var cache = new Map();
	var defaultLocale = "en";
	function normalizeLocales(locales) {
		return [...Array.isArray(locales) ? locales : [locales], defaultLocale];
	}
	function date(locales, value, format) {
		const _locales = normalizeLocales(locales);
		if (!format) format = "default";
		let o;
		if (typeof format === "string") {
			o = {
				day: "numeric",
				month: "short",
				year: "numeric"
			};
			switch (format) {
				case "full": o.weekday = "long";
				case "long":
					o.month = "long";
					break;
				case "short": o.month = "numeric";
			}
		} else o = format;
		return getMemoized(() => cacheKey("date", _locales, format), () => new Intl.DateTimeFormat(_locales, o)).format(isString(value) ? new Date(value) : value);
	}
	function time(locales, value, format) {
		let o;
		if (!format) format = "default";
		if (typeof format === "string") {
			o = {
				second: "numeric",
				minute: "numeric",
				hour: "numeric"
			};
			switch (format) {
				case "full":
				case "long":
					o.timeZoneName = "short";
					break;
				case "short": delete o.second;
			}
		} else o = format;
		return date(locales, value, o);
	}
	function number(locales, value, format) {
		const _locales = normalizeLocales(locales);
		return getMemoized(() => cacheKey("number", _locales, format), () => new Intl.NumberFormat(_locales, format)).format(value);
	}
	function plural(locales, ordinal, value, { offset = 0, ...rules }) {
		const _locales = normalizeLocales(locales);
		const plurals = ordinal ? getMemoized(() => cacheKey("plural-ordinal", _locales), () => new Intl.PluralRules(_locales, { type: "ordinal" })) : getMemoized(() => cacheKey("plural-cardinal", _locales), () => new Intl.PluralRules(_locales, { type: "cardinal" }));
		return rules[value] ?? rules[plurals.select(value - offset)] ?? rules.other;
	}
	function getMemoized(getKey, construct) {
		const key = getKey();
		let formatter = cache.get(key);
		if (!formatter) {
			formatter = construct();
			cache.set(key, formatter);
		}
		return formatter;
	}
	function cacheKey(type, locales, options) {
		return `${type}-${locales.join("-")}-${JSON.stringify(options)}`;
	}
	var ESCAPE_SEQUENCE_REGEX = /\\u[a-fA-F0-9]{4}|\\x[a-fA-F0-9]{2}/;
	var decodeEscapeSequences = (str) => {
		return str.replace(/\\u([a-fA-F0-9]{4})|\\x([a-fA-F0-9]{2})/g, (_, unicode, hex) => {
			if (unicode) {
				const codePoint = parseInt(unicode, 16);
				return String.fromCharCode(codePoint);
			} else {
				const codePoint = parseInt(hex, 16);
				return String.fromCharCode(codePoint);
			}
		});
	};
	var OCTOTHORPE_PH = "%__lingui_octothorpe__%";
	var getDefaultFormats = (locale, passedLocales, formats = {}) => {
		const locales = passedLocales || locale;
		const style = (format) => {
			if (typeof format === "object") return format;
			return formats[format];
		};
		const replaceOctothorpe = (value, message) => {
			const numberFormat = Object.keys(formats).length ? style("number") : void 0;
			const valueStr = number(locales, value, numberFormat);
			return message.replace(new RegExp(OCTOTHORPE_PH, "g"), valueStr);
		};
		return {
			plural: (value, cases) => {
				const { offset = 0 } = cases;
				const message = plural(locales, false, value, cases);
				return replaceOctothorpe(value - offset, message);
			},
			selectordinal: (value, cases) => {
				const { offset = 0 } = cases;
				const message = plural(locales, true, value, cases);
				return replaceOctothorpe(value - offset, message);
			},
			select: selectFormatter,
			number: (value, format) => number(locales, value, style(format) || { style: format }),
			date: (value, format) => date(locales, value, style(format) || format),
			time: (value, format) => time(locales, value, style(format) || format)
		};
	};
	var selectFormatter = (value, rules) => (Object.prototype.hasOwnProperty.call(rules, value) ? rules[value] : void 0) ?? rules.other;
	function interpolate(translation, locale, locales) {
		return (values = {}, formats, variables) => {
			const formatters = getDefaultFormats(locale, locales, formats);
			const getValue = (name) => {
				const variable = variables?.[name];
				return values[name] ?? (isFunction(variable) ? variable() : variable);
			};
			const formatMessage = (tokens, replaceOctothorpe = false) => {
				if (!Array.isArray(tokens)) return tokens;
				return tokens.reduce((message, token) => {
					if (token === "#" && replaceOctothorpe) return message + OCTOTHORPE_PH;
					if (isString(token)) return message + token;
					const [name, type, format] = token;
					let interpolatedFormat = {};
					if (type === "plural" || type === "selectordinal" || type === "select") Object.entries(format).forEach(([key, value2]) => {
						interpolatedFormat[key] = formatMessage(value2, type === "plural" || type === "selectordinal");
					});
					else interpolatedFormat = format;
					let value;
					if (type) value = (0, formatters[type])(getValue(name), interpolatedFormat);
					else value = getValue(name);
					if (value == null) return message;
					return message + value;
				}, "");
			};
			const result = formatMessage(translation);
			if (isString(result) && ESCAPE_SEQUENCE_REGEX.test(result)) return decodeEscapeSequences(result);
			if (isString(result)) return result;
			return result ? String(result) : "";
		};
	}
	var EventEmitter = class {
		_events = {};
		on(event, listener) {
			this._events[event] ??= new Set();
			this._events[event].add(listener);
			return () => this.removeListener(event, listener);
		}
		removeListener(event, listener) {
			const listeners = this._events[event];
			listeners?.delete(listener);
			if (listeners?.size === 0) delete this._events[event];
		}
		emit(event, ...args) {
			const listeners = this._events[event];
			if (!listeners) return;
			for (const listener of [...listeners]) listener.apply(this, args);
		}
	};
	var I18n = class extends EventEmitter {
		_locale = "";
		_locales;
		_messages = {};
		_variables = {};
		_missing;
		_messageCompiler;
		constructor(params) {
			super();
			if (params.missing != null) this._missing = params.missing;
			if (params.messages != null) this.load(params.messages);
			if (params.variables != null) this._variables = { ...params.variables };
			if (typeof params.locale === "string" || params.locales) this.activate(params.locale ?? defaultLocale, params.locales);
		}
		get locale() {
			return this._locale;
		}
		get locales() {
			return this._locales;
		}
		get messages() {
			return this._messages[this._locale] ?? {};
		}
		get variables() {
			return this._variables;
		}
		setVariable(name, value) {
			if (value === void 0) delete this._variables[name];
			else this._variables[name] = value;
			this.emit("change");
			return this;
		}
		setVariables(variables) {
			this._variables = { ...isFunction(variables) ? variables(this._variables) : variables };
			this.emit("change");
			return this;
		}
		setMessagesCompiler(compiler) {
			this._messageCompiler = compiler;
			return this;
		}
		_load(locale, messages) {
			const maybeMessages = Object.prototype.hasOwnProperty.call(this._messages, locale) ? this._messages[locale] : void 0;
			if (!maybeMessages) this._messages[locale] = messages;
			else Object.assign(maybeMessages, messages);
		}
		load(localeOrMessages, messages) {
			if (typeof localeOrMessages == "string" && typeof messages === "object") this._load(localeOrMessages, messages);
			else Object.entries(localeOrMessages).forEach(([locale, messages2]) => this._load(locale, messages2));
			this.emit("change");
		}
		loadAndActivate({ locale, locales, messages }) {
			this._locale = locale;
			this._locales = locales || void 0;
			this._messages[this._locale] = messages;
			this.emit("change");
		}
		activate(locale, locales) {
			this._locale = locale;
			this._locales = locales;
			this.emit("change");
		}
		_(id, values, options) {
			if (!this.locale) throw new Error("Lingui: Attempted to call a translation function without setting a locale.\nMake sure to call `i18n.activate(locale)` before using Lingui functions.\nThis issue may also occur due to a race condition in your initialization logic.");
			let message = options?.message;
			if (!id) id = "";
			if (!isString(id)) {
				values = id.values || values;
				message = id.message;
				id = id.id;
			}
			const messages = this.messages;
			const messageForId = Object.prototype.hasOwnProperty.call(messages, id) ? messages[id] : void 0;
			const messageMissing = messageForId === void 0;
			const missing = this._missing;
			if (missing && messageMissing) return isFunction(missing) ? missing(this._locale, id) : missing;
			if (messageMissing) this.emit("missing", {
				id,
				locale: this._locale
			});
			let translation = messageForId || message || id;
			if (isString(translation)) {
				if (this._messageCompiler) translation = this._messageCompiler(translation);
				else console.warn(`Uncompiled message detected! Message:

> ${translation}

That means you use raw catalog or your catalog doesn't have a translation for the message and fallback was used.
ICU features such as interpolation and plurals will not work properly for that message.

Please compile your catalog first.
`);
			}
			if (isString(translation) && ESCAPE_SEQUENCE_REGEX.test(translation)) return decodeEscapeSequences(translation);
			if (isString(translation)) return translation;
			return interpolate(translation, this._locale, this._locales)(values, options?.formats, this._variables);
		}
		t = this._.bind(this);
		date(value, format) {
			return date(this._locales || this._locale, value, format);
		}
		number(value, format) {
			return number(this._locales || this._locale, value, format);
		}
	};
	function setupI18n(params = {}) {
		return new I18n(params);
	}
	var i18n = setupI18n();
	var messages$1 = JSON.parse("{\"GS2Ofk\":[\"Close\"],\"GkmQEj\":[\"Your browser blocked fullscreen\"],\"HMDSro\":[\"Exit fullscreen\"],\"MAe0ji\":[\"Waiting for player\"],\"SEejqI\":[\"Drag panel\"],\"WgyL1U\":[\"Live\"],\"YRWh6V\":[\"Bilibili\"],\"a0tYJX\":[\"Reconnect\"],\"anZqQv\":[\"Shrink video\"],\"bhIRdp\":[\"Side by side\"],\"eVS_Qx\":[\"Mini player\"],\"hovZLK\":[\"Enlarge video\"],\"kqNkJF\":[\"Douyu\"],\"sgaIOj\":[\"Fullscreen\"],\"vmZEKu\":[\"Floating map\"],\"yvwMWs\":[\"Open Watch3D on this page\"]}");
	var messages = JSON.parse("{\"GS2Ofk\":[\"关闭\"],\"GkmQEj\":[\"浏览器未允许全屏\"],\"HMDSro\":[\"退出全屏\"],\"MAe0ji\":[\"等待原站播放器\"],\"SEejqI\":[\"拖动面板\"],\"WgyL1U\":[\"直播\"],\"YRWh6V\":[\"哔哩哔哩\"],\"a0tYJX\":[\"重连\"],\"anZqQv\":[\"缩小视频\"],\"bhIRdp\":[\"双屏\"],\"eVS_Qx\":[\"小窗\"],\"hovZLK\":[\"放大视频\"],\"kqNkJF\":[\"斗鱼\"],\"sgaIOj\":[\"全屏\"],\"vmZEKu\":[\"悬浮沙盘\"],\"yvwMWs\":[\"在此页面打开 Watch3D\"]}");
	function resolveLocale(language, languages) {
		if (language !== "auto") return language;
		for (const tag of languages) {
			if (/^zh(?:-|$)/i.test(tag)) return "zh-CN";
			if (/^en(?:-|$)/i.test(tag)) return "en-US";
		}
		return "en-US";
	}
	function browserLocale(language = "auto") {
		const browser = globalThis.navigator;
		return resolveLocale(language, browser?.languages?.length ? browser.languages : [browser?.language ?? ""]);
	}
	i18n.load({
		"zh-CN": messages,
		"en-US": messages$1
	});
	i18n.activate(browserLocale());
	var _GM_xmlhttpRequest = (() => typeof GM_xmlhttpRequest != "undefined" ? GM_xmlhttpRequest : void 0)();
	var _unsafeWindow = (() => typeof unsafeWindow != "undefined" ? unsafeWindow : void 0)();
	var BRIDGE_LATEST_VERSION = "0.4.1";
	var core_default = ";(function (root, factory) {\n	if (typeof exports === \"object\") {\n		// CommonJS\n		module.exports = exports = factory();\n	}\n	else if (typeof define === \"function\" && define.amd) {\n		// AMD\n		define([], factory);\n	}\n	else {\n		// Global (browser)\n		root.CryptoJS = factory();\n	}\n}(this, function () {\n\n	/*globals window, global, require*/\n\n	/**\n	 * CryptoJS core components.\n	 */\n	var CryptoJS = CryptoJS || (function (Math, undefined) {\n\n	    var crypto;\n\n	    // Native crypto from window (Browser)\n	    if (typeof window !== 'undefined' && window.crypto) {\n	        crypto = window.crypto;\n	    }\n\n	    // Native crypto in web worker (Browser)\n	    if (typeof self !== 'undefined' && self.crypto) {\n	        crypto = self.crypto;\n	    }\n\n	    // Native crypto from worker\n	    if (typeof globalThis !== 'undefined' && globalThis.crypto) {\n	        crypto = globalThis.crypto;\n	    }\n\n	    // Native (experimental IE 11) crypto from window (Browser)\n	    if (!crypto && typeof window !== 'undefined' && window.msCrypto) {\n	        crypto = window.msCrypto;\n	    }\n\n	    // Native crypto from global (NodeJS)\n	    if (!crypto && typeof global !== 'undefined' && global.crypto) {\n	        crypto = global.crypto;\n	    }\n\n	    // Native crypto import via require (NodeJS)\n	    if (!crypto && typeof require === 'function') {\n	        try {\n	            crypto = require('crypto');\n	        } catch (err) {}\n	    }\n\n	    /*\n	     * Cryptographically secure pseudorandom number generator\n	     *\n	     * As Math.random() is cryptographically not safe to use\n	     */\n	    var cryptoSecureRandomInt = function () {\n	        if (crypto) {\n	            // Use getRandomValues method (Browser)\n	            if (typeof crypto.getRandomValues === 'function') {\n	                try {\n	                    return crypto.getRandomValues(new Uint32Array(1))[0];\n	                } catch (err) {}\n	            }\n\n	            // Use randomBytes method (NodeJS)\n	            if (typeof crypto.randomBytes === 'function') {\n	                try {\n	                    return crypto.randomBytes(4).readInt32LE();\n	                } catch (err) {}\n	            }\n	        }\n\n	        throw new Error('Native crypto module could not be used to get secure random number.');\n	    };\n\n	    /*\n	     * Local polyfill of Object.create\n\n	     */\n	    var create = Object.create || (function () {\n	        function F() {}\n\n	        return function (obj) {\n	            var subtype;\n\n	            F.prototype = obj;\n\n	            subtype = new F();\n\n	            F.prototype = null;\n\n	            return subtype;\n	        };\n	    }());\n\n	    /**\n	     * CryptoJS namespace.\n	     */\n	    var C = {};\n\n	    /**\n	     * Library namespace.\n	     */\n	    var C_lib = C.lib = {};\n\n	    /**\n	     * Base object for prototypal inheritance.\n	     */\n	    var Base = C_lib.Base = (function () {\n\n\n	        return {\n	            /**\n	             * Creates a new object that inherits from this object.\n	             *\n	             * @param {Object} overrides Properties to copy into the new object.\n	             *\n	             * @return {Object} The new object.\n	             *\n	             * @static\n	             *\n	             * @example\n	             *\n	             *     var MyType = CryptoJS.lib.Base.extend({\n	             *         field: 'value',\n	             *\n	             *         method: function () {\n	             *         }\n	             *     });\n	             */\n	            extend: function (overrides) {\n	                // Spawn\n	                var subtype = create(this);\n\n	                // Augment\n	                if (overrides) {\n	                    subtype.mixIn(overrides);\n	                }\n\n	                // Create default initializer\n	                if (!subtype.hasOwnProperty('init') || this.init === subtype.init) {\n	                    subtype.init = function () {\n	                        subtype.$super.init.apply(this, arguments);\n	                    };\n	                }\n\n	                // Initializer's prototype is the subtype object\n	                subtype.init.prototype = subtype;\n\n	                // Reference supertype\n	                subtype.$super = this;\n\n	                return subtype;\n	            },\n\n	            /**\n	             * Extends this object and runs the init method.\n	             * Arguments to create() will be passed to init().\n	             *\n	             * @return {Object} The new object.\n	             *\n	             * @static\n	             *\n	             * @example\n	             *\n	             *     var instance = MyType.create();\n	             */\n	            create: function () {\n	                var instance = this.extend();\n	                instance.init.apply(instance, arguments);\n\n	                return instance;\n	            },\n\n	            /**\n	             * Initializes a newly created object.\n	             * Override this method to add some logic when your objects are created.\n	             *\n	             * @example\n	             *\n	             *     var MyType = CryptoJS.lib.Base.extend({\n	             *         init: function () {\n	             *             // ...\n	             *         }\n	             *     });\n	             */\n	            init: function () {\n	            },\n\n	            /**\n	             * Copies properties into this object.\n	             *\n	             * @param {Object} properties The properties to mix in.\n	             *\n	             * @example\n	             *\n	             *     MyType.mixIn({\n	             *         field: 'value'\n	             *     });\n	             */\n	            mixIn: function (properties) {\n	                for (var propertyName in properties) {\n	                    if (properties.hasOwnProperty(propertyName)) {\n	                        this[propertyName] = properties[propertyName];\n	                    }\n	                }\n\n	                // IE won't copy toString using the loop above\n	                if (properties.hasOwnProperty('toString')) {\n	                    this.toString = properties.toString;\n	                }\n	            },\n\n	            /**\n	             * Creates a copy of this object.\n	             *\n	             * @return {Object} The clone.\n	             *\n	             * @example\n	             *\n	             *     var clone = instance.clone();\n	             */\n	            clone: function () {\n	                return this.init.prototype.extend(this);\n	            }\n	        };\n	    }());\n\n	    /**\n	     * An array of 32-bit words.\n	     *\n	     * @property {Array} words The array of 32-bit words.\n	     * @property {number} sigBytes The number of significant bytes in this word array.\n	     */\n	    var WordArray = C_lib.WordArray = Base.extend({\n	        /**\n	         * Initializes a newly created word array.\n	         *\n	         * @param {Array} words (Optional) An array of 32-bit words.\n	         * @param {number} sigBytes (Optional) The number of significant bytes in the words.\n	         *\n	         * @example\n	         *\n	         *     var wordArray = CryptoJS.lib.WordArray.create();\n	         *     var wordArray = CryptoJS.lib.WordArray.create([0x00010203, 0x04050607]);\n	         *     var wordArray = CryptoJS.lib.WordArray.create([0x00010203, 0x04050607], 6);\n	         */\n	        init: function (words, sigBytes) {\n	            words = this.words = words || [];\n\n	            if (sigBytes != undefined) {\n	                this.sigBytes = sigBytes;\n	            } else {\n	                this.sigBytes = words.length * 4;\n	            }\n	        },\n\n	        /**\n	         * Converts this word array to a string.\n	         *\n	         * @param {Encoder} encoder (Optional) The encoding strategy to use. Default: CryptoJS.enc.Hex\n	         *\n	         * @return {string} The stringified word array.\n	         *\n	         * @example\n	         *\n	         *     var string = wordArray + '';\n	         *     var string = wordArray.toString();\n	         *     var string = wordArray.toString(CryptoJS.enc.Utf8);\n	         */\n	        toString: function (encoder) {\n	            return (encoder || Hex).stringify(this);\n	        },\n\n	        /**\n	         * Concatenates a word array to this word array.\n	         *\n	         * @param {WordArray} wordArray The word array to append.\n	         *\n	         * @return {WordArray} This word array.\n	         *\n	         * @example\n	         *\n	         *     wordArray1.concat(wordArray2);\n	         */\n	        concat: function (wordArray) {\n	            // Shortcuts\n	            var thisWords = this.words;\n	            var thatWords = wordArray.words;\n	            var thisSigBytes = this.sigBytes;\n	            var thatSigBytes = wordArray.sigBytes;\n\n	            // Clamp excess bits\n	            this.clamp();\n\n	            // Concat\n	            if (thisSigBytes % 4) {\n	                // Copy one byte at a time\n	                for (var i = 0; i < thatSigBytes; i++) {\n	                    var thatByte = (thatWords[i >>> 2] >>> (24 - (i % 4) * 8)) & 0xff;\n	                    thisWords[(thisSigBytes + i) >>> 2] |= thatByte << (24 - ((thisSigBytes + i) % 4) * 8);\n	                }\n	            } else {\n	                // Copy one word at a time\n	                for (var j = 0; j < thatSigBytes; j += 4) {\n	                    thisWords[(thisSigBytes + j) >>> 2] = thatWords[j >>> 2];\n	                }\n	            }\n	            this.sigBytes += thatSigBytes;\n\n	            // Chainable\n	            return this;\n	        },\n\n	        /**\n	         * Removes insignificant bits.\n	         *\n	         * @example\n	         *\n	         *     wordArray.clamp();\n	         */\n	        clamp: function () {\n	            // Shortcuts\n	            var words = this.words;\n	            var sigBytes = this.sigBytes;\n\n	            // Clamp\n	            words[sigBytes >>> 2] &= 0xffffffff << (32 - (sigBytes % 4) * 8);\n	            words.length = Math.ceil(sigBytes / 4);\n	        },\n\n	        /**\n	         * Creates a copy of this word array.\n	         *\n	         * @return {WordArray} The clone.\n	         *\n	         * @example\n	         *\n	         *     var clone = wordArray.clone();\n	         */\n	        clone: function () {\n	            var clone = Base.clone.call(this);\n	            clone.words = this.words.slice(0);\n\n	            return clone;\n	        },\n\n	        /**\n	         * Creates a word array filled with random bytes.\n	         *\n	         * @param {number} nBytes The number of random bytes to generate.\n	         *\n	         * @return {WordArray} The random word array.\n	         *\n	         * @static\n	         *\n	         * @example\n	         *\n	         *     var wordArray = CryptoJS.lib.WordArray.random(16);\n	         */\n	        random: function (nBytes) {\n	            var words = [];\n\n	            for (var i = 0; i < nBytes; i += 4) {\n	                words.push(cryptoSecureRandomInt());\n	            }\n\n	            return new WordArray.init(words, nBytes);\n	        }\n	    });\n\n	    /**\n	     * Encoder namespace.\n	     */\n	    var C_enc = C.enc = {};\n\n	    /**\n	     * Hex encoding strategy.\n	     */\n	    var Hex = C_enc.Hex = {\n	        /**\n	         * Converts a word array to a hex string.\n	         *\n	         * @param {WordArray} wordArray The word array.\n	         *\n	         * @return {string} The hex string.\n	         *\n	         * @static\n	         *\n	         * @example\n	         *\n	         *     var hexString = CryptoJS.enc.Hex.stringify(wordArray);\n	         */\n	        stringify: function (wordArray) {\n	            // Shortcuts\n	            var words = wordArray.words;\n	            var sigBytes = wordArray.sigBytes;\n\n	            // Convert\n	            var hexChars = [];\n	            for (var i = 0; i < sigBytes; i++) {\n	                var bite = (words[i >>> 2] >>> (24 - (i % 4) * 8)) & 0xff;\n	                hexChars.push((bite >>> 4).toString(16));\n	                hexChars.push((bite & 0x0f).toString(16));\n	            }\n\n	            return hexChars.join('');\n	        },\n\n	        /**\n	         * Converts a hex string to a word array.\n	         *\n	         * @param {string} hexStr The hex string.\n	         *\n	         * @return {WordArray} The word array.\n	         *\n	         * @static\n	         *\n	         * @example\n	         *\n	         *     var wordArray = CryptoJS.enc.Hex.parse(hexString);\n	         */\n	        parse: function (hexStr) {\n	            // Shortcut\n	            var hexStrLength = hexStr.length;\n\n	            // Convert\n	            var words = [];\n	            for (var i = 0; i < hexStrLength; i += 2) {\n	                words[i >>> 3] |= parseInt(hexStr.substr(i, 2), 16) << (24 - (i % 8) * 4);\n	            }\n\n	            return new WordArray.init(words, hexStrLength / 2);\n	        }\n	    };\n\n	    /**\n	     * Latin1 encoding strategy.\n	     */\n	    var Latin1 = C_enc.Latin1 = {\n	        /**\n	         * Converts a word array to a Latin1 string.\n	         *\n	         * @param {WordArray} wordArray The word array.\n	         *\n	         * @return {string} The Latin1 string.\n	         *\n	         * @static\n	         *\n	         * @example\n	         *\n	         *     var latin1String = CryptoJS.enc.Latin1.stringify(wordArray);\n	         */\n	        stringify: function (wordArray) {\n	            // Shortcuts\n	            var words = wordArray.words;\n	            var sigBytes = wordArray.sigBytes;\n\n	            // Convert\n	            var latin1Chars = [];\n	            for (var i = 0; i < sigBytes; i++) {\n	                var bite = (words[i >>> 2] >>> (24 - (i % 4) * 8)) & 0xff;\n	                latin1Chars.push(String.fromCharCode(bite));\n	            }\n\n	            return latin1Chars.join('');\n	        },\n\n	        /**\n	         * Converts a Latin1 string to a word array.\n	         *\n	         * @param {string} latin1Str The Latin1 string.\n	         *\n	         * @return {WordArray} The word array.\n	         *\n	         * @static\n	         *\n	         * @example\n	         *\n	         *     var wordArray = CryptoJS.enc.Latin1.parse(latin1String);\n	         */\n	        parse: function (latin1Str) {\n	            // Shortcut\n	            var latin1StrLength = latin1Str.length;\n\n	            // Convert\n	            var words = [];\n	            for (var i = 0; i < latin1StrLength; i++) {\n	                words[i >>> 2] |= (latin1Str.charCodeAt(i) & 0xff) << (24 - (i % 4) * 8);\n	            }\n\n	            return new WordArray.init(words, latin1StrLength);\n	        }\n	    };\n\n	    /**\n	     * UTF-8 encoding strategy.\n	     */\n	    var Utf8 = C_enc.Utf8 = {\n	        /**\n	         * Converts a word array to a UTF-8 string.\n	         *\n	         * @param {WordArray} wordArray The word array.\n	         *\n	         * @return {string} The UTF-8 string.\n	         *\n	         * @static\n	         *\n	         * @example\n	         *\n	         *     var utf8String = CryptoJS.enc.Utf8.stringify(wordArray);\n	         */\n	        stringify: function (wordArray) {\n	            try {\n	                return decodeURIComponent(escape(Latin1.stringify(wordArray)));\n	            } catch (e) {\n	                throw new Error('Malformed UTF-8 data');\n	            }\n	        },\n\n	        /**\n	         * Converts a UTF-8 string to a word array.\n	         *\n	         * @param {string} utf8Str The UTF-8 string.\n	         *\n	         * @return {WordArray} The word array.\n	         *\n	         * @static\n	         *\n	         * @example\n	         *\n	         *     var wordArray = CryptoJS.enc.Utf8.parse(utf8String);\n	         */\n	        parse: function (utf8Str) {\n	            return Latin1.parse(unescape(encodeURIComponent(utf8Str)));\n	        }\n	    };\n\n	    /**\n	     * Abstract buffered block algorithm template.\n	     *\n	     * The property blockSize must be implemented in a concrete subtype.\n	     *\n	     * @property {number} _minBufferSize The number of blocks that should be kept unprocessed in the buffer. Default: 0\n	     */\n	    var BufferedBlockAlgorithm = C_lib.BufferedBlockAlgorithm = Base.extend({\n	        /**\n	         * Resets this block algorithm's data buffer to its initial state.\n	         *\n	         * @example\n	         *\n	         *     bufferedBlockAlgorithm.reset();\n	         */\n	        reset: function () {\n	            // Initial values\n	            this._data = new WordArray.init();\n	            this._nDataBytes = 0;\n	        },\n\n	        /**\n	         * Adds new data to this block algorithm's buffer.\n	         *\n	         * @param {WordArray|string} data The data to append. Strings are converted to a WordArray using UTF-8.\n	         *\n	         * @example\n	         *\n	         *     bufferedBlockAlgorithm._append('data');\n	         *     bufferedBlockAlgorithm._append(wordArray);\n	         */\n	        _append: function (data) {\n	            // Convert string to WordArray, else assume WordArray already\n	            if (typeof data == 'string') {\n	                data = Utf8.parse(data);\n	            }\n\n	            // Append\n	            this._data.concat(data);\n	            this._nDataBytes += data.sigBytes;\n	        },\n\n	        /**\n	         * Processes available data blocks.\n	         *\n	         * This method invokes _doProcessBlock(offset), which must be implemented by a concrete subtype.\n	         *\n	         * @param {boolean} doFlush Whether all blocks and partial blocks should be processed.\n	         *\n	         * @return {WordArray} The processed data.\n	         *\n	         * @example\n	         *\n	         *     var processedData = bufferedBlockAlgorithm._process();\n	         *     var processedData = bufferedBlockAlgorithm._process(!!'flush');\n	         */\n	        _process: function (doFlush) {\n	            var processedWords;\n\n	            // Shortcuts\n	            var data = this._data;\n	            var dataWords = data.words;\n	            var dataSigBytes = data.sigBytes;\n	            var blockSize = this.blockSize;\n	            var blockSizeBytes = blockSize * 4;\n\n	            // Count blocks ready\n	            var nBlocksReady = dataSigBytes / blockSizeBytes;\n	            if (doFlush) {\n	                // Round up to include partial blocks\n	                nBlocksReady = Math.ceil(nBlocksReady);\n	            } else {\n	                // Round down to include only full blocks,\n	                // less the number of blocks that must remain in the buffer\n	                nBlocksReady = Math.max((nBlocksReady | 0) - this._minBufferSize, 0);\n	            }\n\n	            // Count words ready\n	            var nWordsReady = nBlocksReady * blockSize;\n\n	            // Count bytes ready\n	            var nBytesReady = Math.min(nWordsReady * 4, dataSigBytes);\n\n	            // Process blocks\n	            if (nWordsReady) {\n	                for (var offset = 0; offset < nWordsReady; offset += blockSize) {\n	                    // Perform concrete-algorithm logic\n	                    this._doProcessBlock(dataWords, offset);\n	                }\n\n	                // Remove processed words\n	                processedWords = dataWords.splice(0, nWordsReady);\n	                data.sigBytes -= nBytesReady;\n	            }\n\n	            // Return processed words\n	            return new WordArray.init(processedWords, nBytesReady);\n	        },\n\n	        /**\n	         * Creates a copy of this object.\n	         *\n	         * @return {Object} The clone.\n	         *\n	         * @example\n	         *\n	         *     var clone = bufferedBlockAlgorithm.clone();\n	         */\n	        clone: function () {\n	            var clone = Base.clone.call(this);\n	            clone._data = this._data.clone();\n\n	            return clone;\n	        },\n\n	        _minBufferSize: 0\n	    });\n\n	    /**\n	     * Abstract hasher template.\n	     *\n	     * @property {number} blockSize The number of 32-bit words this hasher operates on. Default: 16 (512 bits)\n	     */\n	    var Hasher = C_lib.Hasher = BufferedBlockAlgorithm.extend({\n	        /**\n	         * Configuration options.\n	         */\n	        cfg: Base.extend(),\n\n	        /**\n	         * Initializes a newly created hasher.\n	         *\n	         * @param {Object} cfg (Optional) The configuration options to use for this hash computation.\n	         *\n	         * @example\n	         *\n	         *     var hasher = CryptoJS.algo.SHA256.create();\n	         */\n	        init: function (cfg) {\n	            // Apply config defaults\n	            this.cfg = this.cfg.extend(cfg);\n\n	            // Set initial values\n	            this.reset();\n	        },\n\n	        /**\n	         * Resets this hasher to its initial state.\n	         *\n	         * @example\n	         *\n	         *     hasher.reset();\n	         */\n	        reset: function () {\n	            // Reset data buffer\n	            BufferedBlockAlgorithm.reset.call(this);\n\n	            // Perform concrete-hasher logic\n	            this._doReset();\n	        },\n\n	        /**\n	         * Updates this hasher with a message.\n	         *\n	         * @param {WordArray|string} messageUpdate The message to append.\n	         *\n	         * @return {Hasher} This hasher.\n	         *\n	         * @example\n	         *\n	         *     hasher.update('message');\n	         *     hasher.update(wordArray);\n	         */\n	        update: function (messageUpdate) {\n	            // Append\n	            this._append(messageUpdate);\n\n	            // Update the hash\n	            this._process();\n\n	            // Chainable\n	            return this;\n	        },\n\n	        /**\n	         * Finalizes the hash computation.\n	         * Note that the finalize operation is effectively a destructive, read-once operation.\n	         *\n	         * @param {WordArray|string} messageUpdate (Optional) A final message update.\n	         *\n	         * @return {WordArray} The hash.\n	         *\n	         * @example\n	         *\n	         *     var hash = hasher.finalize();\n	         *     var hash = hasher.finalize('message');\n	         *     var hash = hasher.finalize(wordArray);\n	         */\n	        finalize: function (messageUpdate) {\n	            // Final message update\n	            if (messageUpdate) {\n	                this._append(messageUpdate);\n	            }\n\n	            // Perform concrete-hasher logic\n	            var hash = this._doFinalize();\n\n	            return hash;\n	        },\n\n	        blockSize: 512/32,\n\n	        /**\n	         * Creates a shortcut function to a hasher's object interface.\n	         *\n	         * @param {Hasher} hasher The hasher to create a helper for.\n	         *\n	         * @return {Function} The shortcut function.\n	         *\n	         * @static\n	         *\n	         * @example\n	         *\n	         *     var SHA256 = CryptoJS.lib.Hasher._createHelper(CryptoJS.algo.SHA256);\n	         */\n	        _createHelper: function (hasher) {\n	            return function (message, cfg) {\n	                return new hasher.init(cfg).finalize(message);\n	            };\n	        },\n\n	        /**\n	         * Creates a shortcut function to the HMAC's object interface.\n	         *\n	         * @param {Hasher} hasher The hasher to use in this HMAC helper.\n	         *\n	         * @return {Function} The shortcut function.\n	         *\n	         * @static\n	         *\n	         * @example\n	         *\n	         *     var HmacSHA256 = CryptoJS.lib.Hasher._createHmacHelper(CryptoJS.algo.SHA256);\n	         */\n	        _createHmacHelper: function (hasher) {\n	            return function (message, key) {\n	                return new C_algo.HMAC.init(hasher, key).finalize(message);\n	            };\n	        }\n	    });\n\n	    /**\n	     * Algorithm namespace.\n	     */\n	    var C_algo = C.algo = {};\n\n	    return C;\n	}(Math));\n\n\n	return CryptoJS;\n\n}));";
	var md5_default = ";(function (root, factory) {\n	if (typeof exports === \"object\") {\n		// CommonJS\n		module.exports = exports = factory(require(\"./core\"));\n	}\n	else if (typeof define === \"function\" && define.amd) {\n		// AMD\n		define([\"./core\"], factory);\n	}\n	else {\n		// Global (browser)\n		factory(root.CryptoJS);\n	}\n}(this, function (CryptoJS) {\n\n	(function (Math) {\n	    // Shortcuts\n	    var C = CryptoJS;\n	    var C_lib = C.lib;\n	    var WordArray = C_lib.WordArray;\n	    var Hasher = C_lib.Hasher;\n	    var C_algo = C.algo;\n\n	    // Constants table\n	    var T = [];\n\n	    // Compute constants\n	    (function () {\n	        for (var i = 0; i < 64; i++) {\n	            T[i] = (Math.abs(Math.sin(i + 1)) * 0x100000000) | 0;\n	        }\n	    }());\n\n	    /**\n	     * MD5 hash algorithm.\n	     */\n	    var MD5 = C_algo.MD5 = Hasher.extend({\n	        _doReset: function () {\n	            this._hash = new WordArray.init([\n	                0x67452301, 0xefcdab89,\n	                0x98badcfe, 0x10325476\n	            ]);\n	        },\n\n	        _doProcessBlock: function (M, offset) {\n	            // Swap endian\n	            for (var i = 0; i < 16; i++) {\n	                // Shortcuts\n	                var offset_i = offset + i;\n	                var M_offset_i = M[offset_i];\n\n	                M[offset_i] = (\n	                    (((M_offset_i << 8)  | (M_offset_i >>> 24)) & 0x00ff00ff) |\n	                    (((M_offset_i << 24) | (M_offset_i >>> 8))  & 0xff00ff00)\n	                );\n	            }\n\n	            // Shortcuts\n	            var H = this._hash.words;\n\n	            var M_offset_0  = M[offset + 0];\n	            var M_offset_1  = M[offset + 1];\n	            var M_offset_2  = M[offset + 2];\n	            var M_offset_3  = M[offset + 3];\n	            var M_offset_4  = M[offset + 4];\n	            var M_offset_5  = M[offset + 5];\n	            var M_offset_6  = M[offset + 6];\n	            var M_offset_7  = M[offset + 7];\n	            var M_offset_8  = M[offset + 8];\n	            var M_offset_9  = M[offset + 9];\n	            var M_offset_10 = M[offset + 10];\n	            var M_offset_11 = M[offset + 11];\n	            var M_offset_12 = M[offset + 12];\n	            var M_offset_13 = M[offset + 13];\n	            var M_offset_14 = M[offset + 14];\n	            var M_offset_15 = M[offset + 15];\n\n	            // Working variables\n	            var a = H[0];\n	            var b = H[1];\n	            var c = H[2];\n	            var d = H[3];\n\n	            // Computation\n	            a = FF(a, b, c, d, M_offset_0,  7,  T[0]);\n	            d = FF(d, a, b, c, M_offset_1,  12, T[1]);\n	            c = FF(c, d, a, b, M_offset_2,  17, T[2]);\n	            b = FF(b, c, d, a, M_offset_3,  22, T[3]);\n	            a = FF(a, b, c, d, M_offset_4,  7,  T[4]);\n	            d = FF(d, a, b, c, M_offset_5,  12, T[5]);\n	            c = FF(c, d, a, b, M_offset_6,  17, T[6]);\n	            b = FF(b, c, d, a, M_offset_7,  22, T[7]);\n	            a = FF(a, b, c, d, M_offset_8,  7,  T[8]);\n	            d = FF(d, a, b, c, M_offset_9,  12, T[9]);\n	            c = FF(c, d, a, b, M_offset_10, 17, T[10]);\n	            b = FF(b, c, d, a, M_offset_11, 22, T[11]);\n	            a = FF(a, b, c, d, M_offset_12, 7,  T[12]);\n	            d = FF(d, a, b, c, M_offset_13, 12, T[13]);\n	            c = FF(c, d, a, b, M_offset_14, 17, T[14]);\n	            b = FF(b, c, d, a, M_offset_15, 22, T[15]);\n\n	            a = GG(a, b, c, d, M_offset_1,  5,  T[16]);\n	            d = GG(d, a, b, c, M_offset_6,  9,  T[17]);\n	            c = GG(c, d, a, b, M_offset_11, 14, T[18]);\n	            b = GG(b, c, d, a, M_offset_0,  20, T[19]);\n	            a = GG(a, b, c, d, M_offset_5,  5,  T[20]);\n	            d = GG(d, a, b, c, M_offset_10, 9,  T[21]);\n	            c = GG(c, d, a, b, M_offset_15, 14, T[22]);\n	            b = GG(b, c, d, a, M_offset_4,  20, T[23]);\n	            a = GG(a, b, c, d, M_offset_9,  5,  T[24]);\n	            d = GG(d, a, b, c, M_offset_14, 9,  T[25]);\n	            c = GG(c, d, a, b, M_offset_3,  14, T[26]);\n	            b = GG(b, c, d, a, M_offset_8,  20, T[27]);\n	            a = GG(a, b, c, d, M_offset_13, 5,  T[28]);\n	            d = GG(d, a, b, c, M_offset_2,  9,  T[29]);\n	            c = GG(c, d, a, b, M_offset_7,  14, T[30]);\n	            b = GG(b, c, d, a, M_offset_12, 20, T[31]);\n\n	            a = HH(a, b, c, d, M_offset_5,  4,  T[32]);\n	            d = HH(d, a, b, c, M_offset_8,  11, T[33]);\n	            c = HH(c, d, a, b, M_offset_11, 16, T[34]);\n	            b = HH(b, c, d, a, M_offset_14, 23, T[35]);\n	            a = HH(a, b, c, d, M_offset_1,  4,  T[36]);\n	            d = HH(d, a, b, c, M_offset_4,  11, T[37]);\n	            c = HH(c, d, a, b, M_offset_7,  16, T[38]);\n	            b = HH(b, c, d, a, M_offset_10, 23, T[39]);\n	            a = HH(a, b, c, d, M_offset_13, 4,  T[40]);\n	            d = HH(d, a, b, c, M_offset_0,  11, T[41]);\n	            c = HH(c, d, a, b, M_offset_3,  16, T[42]);\n	            b = HH(b, c, d, a, M_offset_6,  23, T[43]);\n	            a = HH(a, b, c, d, M_offset_9,  4,  T[44]);\n	            d = HH(d, a, b, c, M_offset_12, 11, T[45]);\n	            c = HH(c, d, a, b, M_offset_15, 16, T[46]);\n	            b = HH(b, c, d, a, M_offset_2,  23, T[47]);\n\n	            a = II(a, b, c, d, M_offset_0,  6,  T[48]);\n	            d = II(d, a, b, c, M_offset_7,  10, T[49]);\n	            c = II(c, d, a, b, M_offset_14, 15, T[50]);\n	            b = II(b, c, d, a, M_offset_5,  21, T[51]);\n	            a = II(a, b, c, d, M_offset_12, 6,  T[52]);\n	            d = II(d, a, b, c, M_offset_3,  10, T[53]);\n	            c = II(c, d, a, b, M_offset_10, 15, T[54]);\n	            b = II(b, c, d, a, M_offset_1,  21, T[55]);\n	            a = II(a, b, c, d, M_offset_8,  6,  T[56]);\n	            d = II(d, a, b, c, M_offset_15, 10, T[57]);\n	            c = II(c, d, a, b, M_offset_6,  15, T[58]);\n	            b = II(b, c, d, a, M_offset_13, 21, T[59]);\n	            a = II(a, b, c, d, M_offset_4,  6,  T[60]);\n	            d = II(d, a, b, c, M_offset_11, 10, T[61]);\n	            c = II(c, d, a, b, M_offset_2,  15, T[62]);\n	            b = II(b, c, d, a, M_offset_9,  21, T[63]);\n\n	            // Intermediate hash value\n	            H[0] = (H[0] + a) | 0;\n	            H[1] = (H[1] + b) | 0;\n	            H[2] = (H[2] + c) | 0;\n	            H[3] = (H[3] + d) | 0;\n	        },\n\n	        _doFinalize: function () {\n	            // Shortcuts\n	            var data = this._data;\n	            var dataWords = data.words;\n\n	            var nBitsTotal = this._nDataBytes * 8;\n	            var nBitsLeft = data.sigBytes * 8;\n\n	            // Add padding\n	            dataWords[nBitsLeft >>> 5] |= 0x80 << (24 - nBitsLeft % 32);\n\n	            var nBitsTotalH = Math.floor(nBitsTotal / 0x100000000);\n	            var nBitsTotalL = nBitsTotal;\n	            dataWords[(((nBitsLeft + 64) >>> 9) << 4) + 15] = (\n	                (((nBitsTotalH << 8)  | (nBitsTotalH >>> 24)) & 0x00ff00ff) |\n	                (((nBitsTotalH << 24) | (nBitsTotalH >>> 8))  & 0xff00ff00)\n	            );\n	            dataWords[(((nBitsLeft + 64) >>> 9) << 4) + 14] = (\n	                (((nBitsTotalL << 8)  | (nBitsTotalL >>> 24)) & 0x00ff00ff) |\n	                (((nBitsTotalL << 24) | (nBitsTotalL >>> 8))  & 0xff00ff00)\n	            );\n\n	            data.sigBytes = (dataWords.length + 1) * 4;\n\n	            // Hash final blocks\n	            this._process();\n\n	            // Shortcuts\n	            var hash = this._hash;\n	            var H = hash.words;\n\n	            // Swap endian\n	            for (var i = 0; i < 4; i++) {\n	                // Shortcut\n	                var H_i = H[i];\n\n	                H[i] = (((H_i << 8)  | (H_i >>> 24)) & 0x00ff00ff) |\n	                       (((H_i << 24) | (H_i >>> 8))  & 0xff00ff00);\n	            }\n\n	            // Return final computed hash\n	            return hash;\n	        },\n\n	        clone: function () {\n	            var clone = Hasher.clone.call(this);\n	            clone._hash = this._hash.clone();\n\n	            return clone;\n	        }\n	    });\n\n	    function FF(a, b, c, d, x, s, t) {\n	        var n = a + ((b & c) | (~b & d)) + x + t;\n	        return ((n << s) | (n >>> (32 - s))) + b;\n	    }\n\n	    function GG(a, b, c, d, x, s, t) {\n	        var n = a + ((b & d) | (c & ~d)) + x + t;\n	        return ((n << s) | (n >>> (32 - s))) + b;\n	    }\n\n	    function HH(a, b, c, d, x, s, t) {\n	        var n = a + (b ^ c ^ d) + x + t;\n	        return ((n << s) | (n >>> (32 - s))) + b;\n	    }\n\n	    function II(a, b, c, d, x, s, t) {\n	        var n = a + (c ^ (b | ~d)) + x + t;\n	        return ((n << s) | (n >>> (32 - s))) + b;\n	    }\n\n	    /**\n	     * Shortcut function to the hasher's object interface.\n	     *\n	     * @param {WordArray|string} message The message to hash.\n	     *\n	     * @return {WordArray} The hash.\n	     *\n	     * @static\n	     *\n	     * @example\n	     *\n	     *     var hash = CryptoJS.MD5('message');\n	     *     var hash = CryptoJS.MD5(wordArray);\n	     */\n	    C.MD5 = Hasher._createHelper(MD5);\n\n	    /**\n	     * Shortcut function to the HMAC's object interface.\n	     *\n	     * @param {WordArray|string} message The message to hash.\n	     * @param {WordArray|string} key The secret key.\n	     *\n	     * @return {WordArray} The HMAC.\n	     *\n	     * @static\n	     *\n	     * @example\n	     *\n	     *     var hmac = CryptoJS.HmacMD5(message, key);\n	     */\n	    C.HmacMD5 = Hasher._createHmacHelper(MD5);\n	}(Math));\n\n\n	return CryptoJS.MD5;\n\n}));";
	function startTime(url) {
		const raw = url.searchParams.get("t") ?? url.searchParams.get("start") ?? new URLSearchParams(url.hash.slice(1)).get("t") ?? "";
		const parts = /^(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?$/i.exec(raw);
		const seconds = parts ? Number(parts[1] ?? 0) * 3600 + Number(parts[2] ?? 0) * 60 + Number(parts[3] ?? 0) : /^\d+(\.\d+)?$/.test(raw) ? Math.floor(Number(raw)) : 0;
		return Number.isSafeInteger(seconds) ? seconds : 0;
	}
	function twitchTime(seconds) {
		return Math.floor(seconds / 3600) + "h" + Math.floor(seconds / 60) % 60 + "m" + seconds % 60 + "s";
	}
	function parseOnlineSource(input) {
		const raw = input.trim();
		if (!raw || /[\s\\]/.test(raw)) return null;
		const value = /^BV1/i.test(raw) ? "https://www.bilibili.com/video/" + raw : /^https?:\/\//i.test(raw) ? raw : "https://" + raw;
		const link = URL.parse(value);
		if (!link || link.port || link.username || link.password) return null;
		const { hostname, searchParams } = link;
		const path = link.pathname.replace(/\/$/, "");
		const startSec = startTime(link);
		if (hostname === "youtu.be" || /^(?:www\.|m\.)?youtube\.com$/.test(hostname)) {
			const live = path.startsWith("/live/");
			const id = hostname === "youtu.be" ? path.slice(1) : path === "/watch" ? searchParams.get("v") : /^\/(?:live|shorts|embed)\/([^/]+)$/.exec(path)?.[1];
			if (!id || !/^[\w-]{11}$/.test(id)) return null;
			const url = new URL("https://www.youtube.com/" + (live ? "live/" : "watch?v=") + id);
			if (startSec) url.searchParams.set("t", startSec + "s");
			return {
				platform: "youtube",
				id,
				live,
				startSec,
				url: url.href
			};
		}
		if (/^(?:www\.|m\.)?twitch\.tv$/.test(hostname)) {
			const video = /^\/videos\/([1-9]\d*)$/.exec(path);
			if (video) {
				const url = "https://www.twitch.tv/videos/" + video[1] + (startSec ? "?t=" + twitchTime(startSec) : "");
				return {
					platform: "twitch",
					id: video[1],
					live: false,
					startSec,
					url
				};
			}
			const id = path.slice(1).toLowerCase();
			if (!/^\w{1,25}$/.test(id) || /^(?:directory|videos|downloads|settings|search|login|signup|subscriptions|inventory|wallet|drops|turbo|bits|following|store|messages|prime|friends)$/.test(id)) return null;
			return {
				platform: "twitch",
				id,
				live: true,
				startSec: 0,
				url: "https://www.twitch.tv/" + id
			};
		}
		if (hostname === "live.bilibili.com") {
			const id = /^\/(?:blanc\/)?([1-9]\d*)$/.exec(path)?.[1];
			if (id) return {
				platform: "bilibili",
				id,
				live: true,
				startSec: 0,
				url: "https://live.bilibili.com/" + id
			};
		}
		if (/^(?:www\.|m\.)?bilibili\.com$/.test(hostname)) {
			const bv = /^\/video\/bv(1[a-z0-9]{9})$/i.exec(path);
			const part = searchParams.get("p") ?? "1";
			if (!bv || !/^[1-9]\d*$/.test(part) || !Number.isSafeInteger(Number(part))) return null;
			const id = "BV" + bv[1];
			const url = "https://www.bilibili.com/video/" + id + "/?p=" + part + (startSec ? "&t=" + startSec : "");
			return {
				platform: "bilibili",
				id,
				page: Number(part),
				live: false,
				startSec,
				url
			};
		}
		return null;
	}
	var referer = "https://www.douyu.com/";
	var allowed = new Set([
		"https://cstv.fragnet.net",
		referer.slice(0, -1),
		"https://m.douyu.com"
	]);
	function allowOrigin(input) {
		if (!input) return;
		try {
			allowed.add(new URL(input).origin);
		} catch {}
	}
	function requestOptions(input, supplied) {
		const url = new URL(input);
		if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) throw new Error("Expected an HTTP(S) URL without credentials");
		const cdn = /(^|\.)(douyu(cdn2?|tv)?\.(cn|com)|akamaized\.net|fragnet\.net|alicdn\.com|myqcloud\.com|qcloudcdn\.com|volcvideo\.com|bytefcdn\.com|byteoversea\.com|wswebcdn\.com|cdn20\.com)$/.test(url.hostname);
		const roomLookup = input.startsWith("https://api.live.bilibili.com/xlive/web-room/v2/index/getRoomPlayInfo?room_id=") && /^[1-9]\d{0,2}$/.test(input.slice(78));
		if (!cdn && !roomLookup && !allowed.has(url.origin)) {
			if (!confirm(`Allow Watch3D to read ${url.origin} anonymously for this page?`)) throw new Error("Stream origin not approved");
			allowed.add(url.origin);
		}
		const headers = {};
		for (const [key, value] of Object.entries(supplied ?? {})) {
			if (key.toLowerCase() === "referer" && value === "https://www.douyu.com/") headers.Referer = referer;
			if (key.toLowerCase() === "range" && typeof value === "string" && /^bytes=\d+-\d*$/.test(value)) headers.Range = value;
		}
		return {
			url: url.href,
			anonymous: true,
			redirect: "follow",
			headers
		};
	}
	function httpError(status, detail) {
		const msg = status ? `HTTP ${status}${detail ? ` (${detail})` : ""}` : detail || "Network error";
		return Object.assign(new Error(msg), { status });
	}
	function request(responseType, url, headers, signal, data) {
		return new Promise((resolve, reject) => {
			signal?.throwIfAborted();
			const options = requestOptions(url, headers);
			if (data) options.headers["Content-Type"] = "application/x-www-form-urlencoded";
			const cleanup = () => signal?.removeEventListener("abort", abort);
			const fail = (error) => {
				cleanup();
				reject(error);
			};
			function abort() {
				fail(new DOMException("Cancelled", "AbortError"));
				handle.abort();
			}
			const handle = _GM_xmlhttpRequest({
				...options,
				method: data ? "POST" : "GET",
				data,
				responseType,
				timeout: 2e4,
				onload(event) {
					cleanup();
					if (event.status >= 200 && event.status < 300) resolve(event.response);
					else reject(httpError(event.status));
				},
				onerror: (e) => fail(httpError(e.status)),
				ontimeout: () => fail(new Error("Request timed out")),
				onabort: () => fail(new DOMException("Cancelled", "AbortError"))
			});
			signal?.addEventListener("abort", abort, { once: true });
		});
	}
	function douyuText(path, signal, body) {
		return request("text", referer + path, { Referer: referer }, signal, body?.toString());
	}
	function fetchText(url, headers) {
		return request("text", url, headers);
	}
	function fetchBinary(url, headers) {
		return request("arraybuffer", url, headers);
	}
	function openStream(url, headers, callbacks) {
		const options = requestOptions(url, headers);
		let handle;
		let reader;
		let timer;
		let closed = false;
		let progressive = false;
		let sentHeaders = false;
		function finish(error, silent = false) {
			if (closed) return;
			closed = true;
			clearTimeout(timer);
			handle?.abort();
			reader?.cancel().catch(() => {});
			if (silent) return;
			if (error) callbacks.onError?.(error);
			else callbacks.onDone?.();
		}
		function accept(event) {
			if (closed || sentHeaders || !event.status) return;
			if (event.status < 200 || event.status >= 300) return finish(httpError(event.status));
			sentHeaders = true;
			const response = {};
			for (const line of (event.responseHeaders || "").split(/\r?\n/)) {
				const i = line.indexOf(":");
				const name = line.slice(0, i).toLowerCase();
				if (i > 0 && !name.startsWith("set-cookie")) response[name] = line.slice(i + 1).trim();
			}
			callbacks.onHeaders?.(event.status, response);
		}
		const stalled = () => finish(new Error("Stream stalled"));
		function chunk(bytes) {
			if (closed || !bytes.length) return;
			clearTimeout(timer);
			timer = window.setTimeout(stalled, 2e4);
			callbacks.onChunk(bytes);
		}
		function fallback() {
			if (closed || progressive || reader) return;
			progressive = true;
			clearTimeout(timer);
			handle?.abort();
			sentHeaders = false;
			let received = 0;
			function progress(event) {
				accept(event);
				const data = event.response;
				if (data?.byteLength > received) {
					const start = received;
					received = data.byteLength;
					chunk(new Uint8Array(data.slice(start)));
				}
			}
			timer = window.setTimeout(stalled, 2e4);
			try {
				handle = _GM_xmlhttpRequest({
					...options,
					method: "GET",
					responseType: "arraybuffer",
					onreadystatechange: accept,
					onprogress: progress,
					onload: (e) => {
						progress(e);
						finish();
					},
					onerror: (e) => finish(httpError(e.status)),
					ontimeout: stalled,
					onabort: () => finish(new Error("Stream aborted"))
				});
			} catch (error) {
				finish(error);
			}
		}
		async function consume(event) {
			if (progressive || closed || reader) return;
			accept(event);
			if (closed || !event.response?.getReader) return;
			clearTimeout(timer);
			timer = window.setTimeout(stalled, 2e4);
			try {
				reader = event.response.getReader();
				while (!closed) {
					const { value, done } = await reader.read();
					if (done) return finish();
					chunk(value);
				}
			} catch (error) {
				finish(error);
			}
		}
		timer = window.setTimeout(fallback, 8e3);
		try {
			handle = _GM_xmlhttpRequest({
				...options,
				method: "GET",
				responseType: "stream",
				fetch: true,
				onloadstart: consume,
				onreadystatechange: (e) => {
					if (!progressive) accept(e);
				},
				onload: (e) => {
					consume(e);
					if (!reader) queueMicrotask(fallback);
				},
				onerror: (e) => {
					if (progressive) return;
					if (reader || e.status) finish(httpError(e.status));
					else queueMicrotask(fallback);
				},
				onabort: () => {
					if (!progressive) finish(new Error("Stream aborted"));
				},
				ontimeout: stalled
			});
		} catch {
			fallback();
		}
		return { abort: () => finish(void 0, true) };
	}
	var sandbox = `<meta http-equiv="Content-Security-Policy"
  content="default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; worker-src blob:">
<script>
onmessage = ({data, ports: [port]}) => {
  const worker = new Worker(URL.createObjectURL(new Blob([data.code], {type:'text/javascript'})));
  worker.onmessage = e => { port.postMessage(e.data); worker.terminate() };
  worker.onerror = () => { port.postMessage(null); worker.terminate() };
  worker.postMessage(data.args);
};
<\/script>`;
	var signer = `${core_default}\n${md5_default}\n
onmessage = ({data:[source, rid, did, tt]}) => {
  const sign = new Function('CryptoJS','window','document','rid','did','tt',
    source + '\\nreturn ub98484234(rid, did, tt);');
  postMessage(sign(CryptoJS, self, {}, rid, did, tt));
};`;
	function signRoom(source, rid, signal) {
		return new Promise((resolve, reject) => {
			signal?.throwIfAborted();
			const frame = document.createElement("iframe");
			const { port1, port2 } = new MessageChannel();
			const did = crypto.randomUUID().replaceAll("-", "");
			const tt = String(Math.floor(Date.now() / 1e3));
			const timer = window.setTimeout(() => done(null), 5e3);
			const abort = () => done(null);
			function done(value) {
				clearTimeout(timer);
				signal?.removeEventListener("abort", abort);
				port1.close();
				frame.remove();
				if (typeof value === "string") resolve(value);
				else reject(signal?.reason ?? new Error("Douyu room signer failed"));
			}
			signal?.addEventListener("abort", abort, { once: true });
			port1.onmessage = (e) => done(e.data);
			frame.hidden = true;
			frame.sandbox.add("allow-scripts");
			frame.onload = () => frame.contentWindow?.postMessage({
				code: signer,
				args: [
					source,
					rid,
					did,
					tt
				]
			}, "*", [port2]);
			frame.srcdoc = sandbox;
			document.documentElement.append(frame);
		});
	}
	async function roomInfo(inputRid, signal) {
		try {
			const { room } = JSON.parse(await douyuText(`betard/${inputRid}`, signal));
			if (room?.show_status != null) return {
				rid: String(room.room_id ?? inputRid),
				title: room.room_name,
				live: Number(room.show_status) === 1,
				html: ""
			};
		} catch {
			signal?.throwIfAborted();
		}
		const html = await douyuText(inputRid, signal).catch(() => "");
		const text = html.replaceAll("\\\"", "\"");
		const rid = text.match(/(?:\$ROOM\.room_id|\broom_id)\s*[:=]\s*"?(\d{1,12})/)?.[1] ?? inputRid;
		if (rid !== inputRid) try {
			const { room } = JSON.parse(await douyuText(`betard/${rid}`, signal));
			if (room?.show_status != null) return {
				rid,
				title: room.room_name,
				live: Number(room.show_status) === 1,
				html
			};
		} catch {
			signal?.throwIfAborted();
		}
		const status = text.match(/(?:"show_status"|ROOM\.show_status)\s*[:=]\s*"?(\d+)/)?.[1];
		return {
			rid,
			title: text.match(/"room_name"\s*:\s*"([^"]+)"/)?.[1] ?? html.match(/<title>([^<]+)/i)?.[1],
			live: status == null ? void 0 : status === "1",
			html
		};
	}
	async function resolveDouyuStream(roomId, options = {}) {
		const inputRid = String(roomId).trim();
		if (!/^\d{1,12}$/.test(inputRid)) throw new Error("Invalid Douyu room ID");
		const { signal, rate = 0, cdn = "" } = options;
		const room = await roomInfo(inputRid, signal);
		const rid = room.rid;
		signal?.throwIfAborted();
		const base = {
			roomId: rid,
			title: room.title,
			headers: { Referer: referer },
			cdn,
			rate
		};
		if (room.live === false) return {
			...base,
			isLive: false
		};
		const script = await douyuText(`swf_api/homeH5Enc?rids=${rid}`, signal).then((raw) => JSON.parse(raw).data?.[`room${rid}`]).catch(() => void 0);
		signal?.throwIfAborted();
		const source = script || (room.html || await douyuText(rid, signal)).match(/<script\b[^>]*>((?:(?!<\/script>)[\s\S])*?function ub98484234[\s\S]*?)<\/script>/i)?.[1];
		if (!source) throw new Error("Missing Douyu room signer");
		const signed = new URLSearchParams(await signRoom(source, rid, signal));
		const body = new URLSearchParams({
			cdn,
			rate: String(rate),
			iar: "0",
			ive: "0",
			hevc: "0"
		});
		for (const key of [
			"v",
			"did",
			"tt",
			"sign"
		]) {
			const value = signed.get(key);
			if (!value) throw new Error(`Missing Douyu parameter: ${key}`);
			body.set(key, value);
		}
		const { error, data } = JSON.parse(await douyuText(`lapi/live/getH5Play/${rid}`, signal, body));
		if (Number(error) !== 0 || !data) throw new Error(`Douyu playback error: ${error}`);
		const flvUrl = data.rtmp_url && data.rtmp_live ? `${data.rtmp_url.replace(/\/$/, "")}/${data.rtmp_live.replace(/^\//, "")}` : void 0;
		const hlsUrl = data.hls_url && data.hls_live ? `${data.hls_url}/${data.hls_live}` : data.hls_url || data.hls;
		if (!flvUrl && !hlsUrl) throw new Error("Douyu returned no playable stream");
		allowOrigin(flvUrl);
		allowOrigin(hlsUrl);
		return {
			...base,
			isLive: true,
			flvUrl,
			hlsUrl,
			cdn: data.rtmp_cdn ?? cdn,
			rate: Number(data.rate ?? rate)
		};
	}
	function isPlayerUrl(url) {
		const { origin, pathname, searchParams } = url;
		switch (origin) {
			case "https://www.youtube.com": return /^\/embed\/[\w-]{11}$/.test(pathname);
			case "https://player.twitch.tv": return pathname === "/" && (/^\w{1,25}$/.test(searchParams.get("channel") ?? "") || /^v[1-9]\d*$/.test(searchParams.get("video") ?? ""));
			case "https://player.bilibili.com": return pathname === "/player.html" && /^BV1[a-zA-Z0-9]{9}$/.test(searchParams.get("bvid") ?? "");
			case "https://www.bilibili.com": return pathname === "/blackboard/live/live-activity-player.html" && /^[1-9]\d*$/.test(searchParams.get("cid") ?? "");
			default: return false;
		}
	}
	function isWatchOrigin(origin) {
		return origin === "https://cs-watch.zxilly.com" || /^http:\/\/(?:localhost|127\.0\.0\.1)(?::\d+)?$/.test(origin);
	}
	function control(video, command) {
		switch (command?.type) {
			case "play":
				if (command.playing === true) video.play().catch(() => {});
				else if (command.playing === false) video.pause();
				break;
			case "seek":
				if (Number.isFinite(video.duration) && Number.isFinite(command.time)) video.currentTime = Math.min(video.duration, Math.max(0, command.time));
				break;
			case "volume": if (Number.isFinite(command.volume) && typeof command.muted === "boolean") {
				video.volume = Math.min(1, Math.max(0, command.volume));
				video.muted = command.muted;
			}
		}
	}
	function serveClock(port, onFirstRead) {
		let presented;
		function sample(command) {
			const video = document.querySelector("#movie_player video.html5-main-video, [data-a-target=\"video-player\"] video, #bilibili-player video, #live-player video, #js-player-video video") ?? document.querySelector("video");
			if (!video || !video.readyState || !(video.duration > 0) || video !== presented && video.readyState < 2 || video.closest?.(".ad-showing")) {
				presented = void 0;
				port.postMessage(null);
				return;
			}
			presented = video;
			if (command) control(video, command);
			const duration = video.closest?.(".ytp-live") ? 1e400 : video.duration;
			port.postMessage({
				time: video.currentTime,
				duration,
				paused: video.paused,
				playbackRate: video.seeking || video.readyState < 3 ? 0 : video.playbackRate ?? 1
			});
		}
		port.onmessage = (event) => {
			onFirstRead?.();
			onFirstRead = void 0;
			sample(event.data);
		};
		sample();
	}
	function installEmbedClock() {
		if (window.parent === window || window.parent !== window.top || !isPlayerUrl(new URL(location.href))) return;
		window.addEventListener("message", (event) => {
			if (!event.isTrusted || event.source !== window.parent || !isWatchOrigin(event.origin) || event.data !== "watch3d:connect-clock" || event.ports.length !== 1) return;
			serveClock(event.ports[0]);
		});
	}
	var PANEL_CONNECT = "watch3d:watch-page";
	var PANEL_HASH = "#watch3d-panel";
	function mediaKey(source) {
		if (!source) return null;
		const part = source.platform === "bilibili" ? source.page : source.platform === "twitch" ? source.live : "";
		return [
			source.platform,
			source.id,
			part
		].join(":");
	}
	var platformHosts = [
		"www.youtube.com",
		"m.youtube.com",
		"www.twitch.tv",
		"m.twitch.tv",
		"www.bilibili.com",
		"m.bilibili.com",
		"live.bilibili.com",
		"www.douyu.com",
		"m.douyu.com"
	];
	function isPlatformOrigin(origin) {
		return platformHosts.some((host) => origin === "https://" + host);
	}
	function parsePageSource(href) {
		const url = URL.parse(href);
		if (!url || !isPlatformOrigin(url.origin) || url.username || url.password) return null;
		if (url.hostname.endsWith(".douyu.com")) {
			const id = /^\/([1-9]\d*)\/?$/.exec(url.pathname)?.[1];
			return id ? {
				platform: "douyu",
				id,
				live: true,
				url: "https://www.douyu.com/" + id,
				startSec: 0
			} : null;
		}
		if (url.pathname.startsWith("/embed/")) return null;
		if (url.hostname === "www.bilibili.com" && url.pathname.startsWith("/list/")) {
			const bv = url.searchParams.get("bvid");
			if (!bv || !/^BV1[a-z0-9]{9}$/i.test(bv)) return null;
			url.pathname = "/video/" + bv;
		}
		return parseOnlineSource(url.href);
	}
	function playerShell() {
		const yt = document.querySelector("#movie_player");
		if (yt) return yt.closest("#player, #player-full-bleed-container") ?? yt;
		const container = document.querySelector("#js-player-video-case");
		if (container && container.parentElement?.querySelector("#js-player-controlbar")) return container.parentElement;
		return document.querySelector("#bilibili-player .bpx-player-video-area, #live-player-ctnr, [data-a-target=\"video-player\"], #js-player-video-case") ?? document.querySelector("#bilibili-player, #live-player, #js-player-video") ?? document.querySelector("video");
	}
	function presentPlayer(slot, yieldToPage) {
		const style = document.createElement("style");
		document.head.append(style);
		let player = null;
		let raised = false;
		function position() {
			const { x, y, width, height } = slot.getBoundingClientRect();
			style.textContent = `
      html { overflow: hidden !important; overscroll-behavior: none !important }
      [data-watch3d-player]:not(:fullscreen) {
        position: fixed !important; inset: ${y}px auto auto ${x}px !important;
        width: ${width}px !important; height: ${height}px !important;
        min-width: 0 !important; min-height: 0 !important; max-width: none !important; max-height: none !important;
        margin: 0 !important; padding: 0 !important; border: 0 !important; border-radius: 7px !important;
        box-sizing: border-box !important; transform: none !important; transition: none !important;
        overflow: hidden !important; background: #000 !important; z-index: 2147483647 !important;
      }
      [data-watch3d-player]::backdrop { pointer-events: none; background: transparent }
      [data-watch3d-player] :is(.playing-mode, .paused-mode) .html5-main-video {
        inset: 0 !important; width: 100% !important; height: 100% !important; object-fit: contain !important;
      }
      [data-watch3d-player] .ytp-chrome-bottom { left: 12px !important; right: 12px !important; width: auto !important }
    `;
		}
		function release() {
			if (player) {
				if (raised) {
					if (player.matches(":popover-open")) player.hidePopover();
					player.removeAttribute("popover");
				}
				player.removeAttribute("data-watch3d-player");
			}
			player = null;
			raised = false;
		}
		function refresh() {
			const next = playerShell();
			if (next !== player) {
				release();
				if (!next) return;
				player = next;
				player.setAttribute("data-watch3d-player", "");
				if (typeof player.showPopover === "function" && !player.hasAttribute("popover")) {
					player.popover = "manual";
					raised = true;
				}
			}
			if (raised && player && !player.matches(":popover-open, :fullscreen")) player.showPopover();
		}
		const observer = new ResizeObserver(position);
		observer.observe(slot);
		window.addEventListener("resize", position);
		document.addEventListener("fullscreenchange", refresh);
		position();
		refresh();
		const poll = window.setInterval(() => {
			const overlay = document.elementFromPoint(window.innerWidth / 2, 20);
			if (overlay && overlay !== slot.getRootNode().host && !document.fullscreenElement && overlay.clientWidth >= window.innerWidth && overlay.clientHeight >= window.innerHeight) {
				yieldToPage();
				return;
			}
			refresh();
		}, 750);
		return () => {
			window.clearInterval(poll);
			window.removeEventListener("resize", position);
			document.removeEventListener("fullscreenchange", refresh);
			observer.disconnect();
			release();
			style.remove();
		};
	}
	var watch_panel_default = ":host{all:initial;z-index:2147483646;pointer-events:none;--lightningcss-light: ;--lightningcss-dark:initial;color-scheme:dark;color:#f4f7f9;--mint:#54edc6;--line:#ffffff21;--surface:#14181b;font:550 14px/1.25 Inter,system-ui,Microsoft YaHei,sans-serif;position:fixed;inset:0}*{box-sizing:border-box}[hidden]{display:none!important}button,strong,header,nav,.station,.caption{align-items:center;display:flex}svg{flex:none;width:18px;height:18px}button{font:inherit;color:#bec8cc;cursor:pointer;background:0 0;border:1px solid #0000;border-radius:7px;justify-content:center;gap:7px;min-width:34px;height:34px;padding-inline:7px}button:hover{color:#fff;background:#ffffff12}button:focus-visible{outline:2px solid var(--mint);outline-offset:-2px}button[aria-pressed=true]{color:var(--mint);background:#53f8cd10;border-color:#54edc6bb}button:disabled{opacity:.45;cursor:default}#launch,section{pointer-events:auto;background:var(--surface);position:absolute}#launch{color:#fff;border-color:#ffffff36;border-radius:12px;height:40px;padding:0 15px 0 12px;font-weight:700;top:40%;right:14px;box-shadow:0 6px 24px #0005}#launch:hover{border-color:var(--mint);background:#202b2b}#launch svg,strong svg{color:var(--mint);width:23px;height:23px}section{flex-direction:column;display:flex;inset:0;overflow:hidden;container-type:inline-size}header{border-bottom:1px solid var(--line);-webkit-user-select:none;user-select:none;white-space:nowrap;gap:6px;min-height:54px;padding:7px 14px 7px 20px}strong{letter-spacing:-.03em;touch-action:none;flex:1;gap:10px;padding-block:6px;font-size:19px;overflow:hidden}strong svg{width:25px;height:25px}nav{border:1px solid var(--line);background:#0002;border-radius:8px;margin-right:8px}nav button{margin:-1px;padding-inline:15px}#close{margin-left:6px}#close:hover{color:#ff9c9c;background:#ec4c5522}#retry{color:#ffd399}main{background:radial-gradient(circle,#b9d6e414 .8px,#0000 1px) 50%/18px 18px,radial-gradient(at 38% 44%,#182427,#0b1013 68%,#080c0e);flex:1;min-height:0;position:relative}iframe{color-scheme:normal;background:0 0;border:0;width:100%;height:100%;display:block}[data-layout=split] iframe{width:54%}aside{background:var(--surface);border:1px solid #ffffff35;border-radius:12px;width:min(46% - 24px,177.778dvh - 256px);padding:0 4px 4px;position:absolute;top:46%;right:16px;transform:translateY(-50%);box-shadow:0 14px 40px #0005}.caption{gap:10px;min-height:40px;padding-inline:10px 0}.station{flex:1;gap:9px;font-size:13px}.station:before{content:\"\";background:var(--mint);border-radius:50%;width:8px;height:8px}.slot{aspect-ratio:16/9;color:#acb6bd;background:#080b0c;border-radius:7px;place-items:center;font-size:13px;display:grid}[data-layout=pip] main{--mini-width:min(29%, 520px, (100dvh - 175px) * 16 / 9)}[data-layout=pip] iframe{width:calc(100% - var(--mini-width) - 24px)}[data-layout=pip] aside{width:var(--mini-width);top:min(15%,118px);transform:none}[data-layout=float]{inset:var(--y,min(12vh, max(12px, 100% - 422px))) 12px auto var(--x,auto);border:1px solid #ffffff35;border-radius:13px;width:min(100% - 24px,clamp(520px,46vw,860px));height:min(100% - 24px,clamp(410px,61vh,720px));box-shadow:0 12px 54px #0007}[data-layout=float] aside{display:none}[data-layout=float] strong{cursor:grab}[data-layout=float] strong:active{cursor:grabbing}@container (width<=640px){header{gap:3px;min-height:45px;padding:5px 8px}strong{gap:6px;font-size:16px}strong svg{width:21px;height:21px}nav{margin-right:3px}nav button{padding-inline:7px}button span{display:none}#close{margin:0}}@container (width<=380px){strong span{display:none}}@media (max-width:800px) and (orientation:portrait){:is([data-layout=split],[data-layout=pip]) main{flex-direction:column-reverse;display:flex}:is([data-layout=split],[data-layout=pip]) iframe{flex:1;width:100%;min-height:0}:is([data-layout=split],[data-layout=pip]) aside{flex:none;width:min(100% - 16px,67dvh);margin:8px auto;position:static;transform:none}[data-layout=pip] aside{width:50%;margin:8px 8px 0 auto}.caption{gap:4px;min-height:32px;padding-inline:5px 0}.caption button{min-width:26px;height:30px;padding-inline:4px}.station{gap:6px;font-size:12px}}";
	var origin = "https://cs-watch.zxilly.com";
	var paths = {
		cube: "M12 2 3 7v10l9 5 9-5V7z M3 7l9 5 9-5 M12 12v10",
		split: "M2 5h20v14H2z M12 5v14",
		pip: "M2 5h20v14H2z M13 11h6v5h-6z",
		float: "M3 7V3h4m10 0h4v4M3 17v4h4m3-10h11v10H10z",
		fullscreen: "M3 9V3h6m6 0h6v6m0 6v6h-6M9 21H3v-6",
		shrink: "M9 3v6H3m18 0h-6V3m0 18v-6h6M3 15h6v6",
		close: "M5 5l14 14M5 19 19 5",
		retry: "M3 11a9 9 0 1 1 2 7 M3 4v7h7"
	};
	function icon(type) {
		const ns = "http://www.w3.org/2000/svg";
		const svg = document.createElementNS(ns, "svg");
		svg.setAttribute("viewBox", "0 0 24 24");
		svg.setAttribute("fill", "none");
		svg.setAttribute("stroke", "currentColor");
		svg.setAttribute("stroke-width", "1.8");
		svg.setAttribute("stroke-linejoin", "round");
		svg.setAttribute("stroke-linecap", "round");
		svg.setAttribute("aria-hidden", "true");
		const path = document.createElementNS(ns, "path");
		path.setAttribute("d", paths[type]);
		svg.append(path);
		return svg;
	}
	function button(id, type, text = false) {
		const element = document.createElement("button");
		element.type = "button";
		element.id = id;
		element.append(icon(type));
		if (text) element.append(document.createElement("span"));
		return element;
	}
	function label(element, title) {
		element.title = title;
		element.setAttribute("aria-label", title);
		const caption = element.querySelector("span");
		if (caption) caption.textContent = title;
	}
	function installWatchPanel() {
		if (document.readyState === "loading") {
			document.addEventListener("DOMContentLoaded", installWatchPanel, { once: true });
			return;
		}
		const host = document.createElement("div");
		host.id = "watch3d-panel-host";
		const root = host.attachShadow({ mode: "open" });
		const style = document.createElement("style");
		style.textContent = watch_panel_default;
		const launch = button("launch", "cube", true);
		label(launch, "Watch3D");
		const panel = document.createElement("section");
		panel.setAttribute("aria-label", "Watch3D");
		panel.tabIndex = -1;
		panel.hidden = true;
		const header = document.createElement("header");
		const handle = document.createElement("strong");
		const brand = document.createElement("span");
		brand.textContent = "Watch3D";
		handle.append(icon("cube"), brand);
		const retry = button("retry", "retry", true);
		const layoutButtons = document.createElement("nav");
		const split = button("split", "split", true);
		const pip = button("pip", "pip", true);
		const float = button("float", "float");
		layoutButtons.append(split, pip, float);
		const fullscreen = button("fullscreen", "fullscreen");
		fullscreen.hidden = !document.fullscreenEnabled;
		const close = button("close", "close");
		header.append(handle, retry, layoutButtons, fullscreen, close);
		const main = document.createElement("main");
		const card = document.createElement("aside");
		const caption = document.createElement("div");
		caption.className = "caption";
		const station = document.createElement("span");
		station.className = "station";
		const toggleSize = button("toggle-size", "pip");
		caption.append(station, toggleSize);
		const slot = document.createElement("div");
		slot.className = "slot";
		card.append(caption, slot);
		main.append(card);
		panel.append(header, main);
		root.append(style, launch, panel);
		let source = parsePageSource(location.href);
		let frame;
		let port;
		let timer;
		let release;
		let layout = "split";
		function refreshLabels() {
			const full = document.fullscreenElement === document.documentElement;
			const small = layout === "pip";
			launch.title = i18n._({ id: "yvwMWs" });
			handle.title = layout === "float" ? i18n._({ id: "SEejqI" }) : "";
			label(retry, i18n._({ id: "a0tYJX" }));
			label(split, i18n._({ id: "bhIRdp" }));
			label(pip, i18n._({ id: "eVS_Qx" }));
			label(float, i18n._({ id: "vmZEKu" }));
			label(close, i18n._({ id: "GS2Ofk" }));
			label(fullscreen, full ? i18n._({ id: "HMDSro" }) : i18n._({ id: "sgaIOj" }));
			fullscreen.replaceChildren(icon(full ? "shrink" : "fullscreen"));
			label(toggleSize, small ? i18n._({ id: "hovZLK" }) : i18n._({ id: "anZqQv" }));
			toggleSize.replaceChildren(icon(small ? "split" : "pip"));
			slot.textContent = i18n._({ id: "MAe0ji" });
			if (source) {
				const platform = {
					twitch: "Twitch",
					youtube: "YouTube",
					bilibili: i18n._({ id: "YRWh6V" }),
					douyu: i18n._({ id: "kqNkJF" })
				}[source.platform];
				station.textContent = platform + (source.live ? " · " + i18n._({ id: "WgyL1U" }) : source.page ? " · P" + source.page : "");
			}
		}
		i18n.on("change", refreshLabels);
		function position(x, y) {
			const left = Math.max(0, Math.min(x, host.clientWidth - panel.offsetWidth));
			const top = Math.max(0, Math.min(y, host.clientHeight - panel.offsetHeight));
			panel.style.setProperty("--x", left + "px");
			panel.style.setProperty("--y", top + "px");
		}
		function fit() {
			if (layout === "float" && panel.style.getPropertyValue("--x")) position(panel.offsetLeft, panel.offsetTop);
		}
		handle.onpointerdown = (event) => {
			if (event.button !== 0 || !event.isPrimary || layout !== "float") return;
			const dx = event.clientX - panel.offsetLeft;
			const dy = event.clientY - panel.offsetTop;
			handle.setPointerCapture(event.pointerId);
			handle.onpointermove = (move) => {
				if (move.pointerId === event.pointerId) position(move.clientX - dx, move.clientY - dy);
			};
		};
		handle.onlostpointercapture = () => {
			handle.onpointermove = null;
		};
		function exitFullscreen() {
			if (document.fullscreenElement === document.documentElement) document.exitFullscreen();
		}
		function setLayout(next) {
			layout = next;
			panel.dataset.layout = layout;
			for (const control of [
				split,
				pip,
				float
			]) control.setAttribute("aria-pressed", String(control.id === layout));
			if (layout === "float") {
				release?.();
				release = void 0;
				exitFullscreen();
				fit();
			} else release ??= presentPlayer(slot, () => setLayout("float"));
			refreshLabels();
		}
		split.onclick = () => setLayout("split");
		pip.onclick = () => setLayout("pip");
		toggleSize.onclick = () => setLayout(layout === "pip" ? "split" : "pip");
		float.onclick = () => setLayout("float");
		fullscreen.onclick = async () => {
			if (document.fullscreenElement) {
				exitFullscreen();
				return;
			}
			if (layout === "float") setLayout("split");
			try {
				await document.documentElement.requestFullscreen();
			} catch {
				fullscreen.title = i18n._({ id: "GkmQEj" });
			}
		};
		function disconnect() {
			window.clearTimeout(timer);
			port?.close();
			port = void 0;
		}
		function escape(event) {
			if (event.key === "Escape" && !event.defaultPrevented && !document.fullscreenElement && layout !== "float") setLayout("float");
		}
		function connect(attempt = 0) {
			disconnect();
			if (!frame?.contentWindow || !source) return;
			retry.hidden = true;
			const { port1, port2 } = new MessageChannel();
			port = port1;
			port1.addEventListener("message", ({ data }) => {
				if (port === port1 && data?.type === "locale" && (data.locale === "zh-CN" || data.locale === "en-US")) i18n.activate(data.locale);
			});
			serveClock(port1, () => {
				if (port !== port1) return;
				window.clearTimeout(timer);
				retry.hidden = true;
			});
			frame.contentWindow.postMessage({
				type: PANEL_CONNECT,
				url: source.url
			}, origin, [port2]);
			timer = window.setTimeout(() => {
				if (attempt < 3) connect(attempt + 1);
				else retry.hidden = false;
			}, 1500);
		}
		function dismiss() {
			disconnect();
			window.removeEventListener("resize", fit);
			window.removeEventListener("keydown", escape);
			document.removeEventListener("fullscreenchange", refreshLabels);
			release?.();
			release = void 0;
			if (frame) {
				exitFullscreen();
				frame.onload = null;
				frame.remove();
				frame = void 0;
			}
			panel.hidden = true;
			launch.hidden = false;
		}
		launch.onclick = () => {
			launch.hidden = true;
			panel.hidden = false;
			retry.hidden = true;
			setLayout("split");
			window.addEventListener("resize", fit);
			window.addEventListener("keydown", escape);
			document.addEventListener("fullscreenchange", refreshLabels);
			frame = document.createElement("iframe");
			frame.title = "Watch3D";
			frame.referrerPolicy = "no-referrer";
			frame.allowFullscreen = true;
			frame.onload = () => connect();
			frame.src = origin + "/" + PANEL_HASH;
			main.prepend(frame);
			panel.focus({ preventScroll: true });
		};
		retry.onclick = () => connect();
		close.onclick = () => {
			dismiss();
			launch.focus({ preventScroll: true });
		};
		host.onkeydown = (event) => {
			if (root.activeElement !== panel || event.key === "Escape") event.stopPropagation();
			escape(event);
		};
		function navigate() {
			const previous = source;
			source = parsePageSource(location.href);
			if (!source) {
				dismiss();
				host.remove();
				return;
			}
			if (!host.isConnected) document.body.append(host);
			refreshLabels();
			if (port && mediaKey(previous) !== mediaKey(source)) connect();
		}
		navigate();
		if (window.navigation) window.navigation.addEventListener("currententrychange", navigate);
		else {
			let href = location.href;
			window.setInterval(() => {
				if (href === location.href) return;
				href = location.href;
				navigate();
			}, 750);
		}
	}
	if (window !== window.top) installEmbedClock();
	else if (isWatchOrigin(location.origin)) {
		const bridge = Object.freeze({
			version: BRIDGE_LATEST_VERSION,
			resolveDouyuStream,
			fetchBinary,
			fetchText,
			openStream
		});
		window.__CS_WATCH3D_BRIDGE__ = _unsafeWindow.__CS_WATCH3D_BRIDGE__ = bridge;
		window.dispatchEvent(new CustomEvent("cs-watch3d-bridge-ready"));
	} else if (isPlatformOrigin(location.origin)) installWatchPanel();
})();
